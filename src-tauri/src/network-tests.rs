use crate::{
    network::*,
    network_commands::{set_proxy_credentials_inner, store_endpoint_credentials, test_proxy_connection_inner},
    proxy_detection::{detect_env_proxies, parse_proxy_uri, parse_windows_proxy_server, probe_local_http_proxy, proxy_connect_status, proxy_connect_status_is_proxy, sanitize_pac_url},
};
use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, thread, time::Duration};

#[test]
fn c7_loaded_proxy_host_drops_userinfo_but_stays_custom() {
    let mut config = crate::models::Config {
        proxy_mode: "custom".into(),
        proxy_host: "fixture-user:fixture-pass@proxy.example.invalid".into(),
        proxy_port: 8080,
        ..Default::default()
    };
    assert!(strip_host_userinfo(&mut config));
    assert_eq!(config.proxy_host, "proxy.example.invalid");
    assert_eq!(config.proxy_mode, "custom");
    assert!(!serde_json::to_string(&config).unwrap().contains("fixture-pass"));
    assert!(!strip_host_userinfo(&mut config), "a clean host is left alone");
}

#[test]
fn c7_abandoned_credentials_survive_only_a_mode_change() {
    let dir = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/proxy-credential-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let a = crate::models::Config {
        proxy_mode: "custom".into(), proxy_host: "a.example.invalid".into(), proxy_port: 8080, ..Default::default()
    };
    let key = draft_endpoint(&a).unwrap().credential_key();
    crate::secrets::save_service_secret(dir.path(), &key, "{\"username\":\"u\",\"password\":\"p\"}").unwrap();
    let mode_only = crate::models::Config { proxy_mode: "none".into(), ..a.clone() };
    forget_abandoned_credentials(dir.path(), &a, &mode_only).unwrap();
    assert!(crate::secrets::load_service_secret(dir.path(), &key).unwrap().is_some());
    let cleared = crate::models::Config { proxy_host: String::new(), ..a.clone() };
    forget_abandoned_credentials(dir.path(), &a, &cleared).unwrap();
    assert!(crate::secrets::load_service_secret(dir.path(), &key).unwrap().is_none());
}

#[test]
fn c7_proxy_authorization_is_a_sensitive_header() {
    let credentials = Credentials::new("fixture-user".into(), "fixture-pass".into()).unwrap();
    let header = credentials.proxy_authorization().unwrap();
    assert!(header.is_sensitive());
    let encoded = header.to_str().unwrap().split_once(' ').unwrap().1;
    assert!(!format!("{header:?}").contains(encoded));
}

#[test]
fn c7_tls_is_desktop_only_without_silent_java_downgrade() {
    let tls = Settings::parse("custom", "https", "Proxy.Example", 8443).unwrap();
    assert_eq!(tls.endpoint().unwrap().url(), "https://proxy.example:8443");
    assert_eq!(
        tls.validate_game_save("launcher"),
        Err(Error::TlsInheritance)
    );
    assert!(tls.validate_game_save("off").is_ok());
    assert!(tls.validate_game_save("system").is_ok());
    assert_eq!(tls.game_args("launcher", &[]), Err(Error::TlsInheritance));
    assert_eq!(
        tls.game_args("launcher", &["-Dhttp.proxyHost=manual".into()]),
        Err(Error::TlsInheritance)
    );
    assert_eq!(tls.installer_args(), Err(Error::TlsInheritance));
    assert!(tls.game_args("off", &[]).unwrap().is_empty());
}

#[test]
fn c7_jvm_defaults_remain_unchanged_and_manual_http_properties_win() {
    let system = Settings::parse("system", "http", "", 0).unwrap();
    assert!(system.game_args("off", &[]).unwrap().is_empty());
    assert_eq!(
        system.installer_args().unwrap(),
        ["-Djava.net.useSystemProxies=true"]
    );
    let disabled = Settings::parse("none", "http", "", 0).unwrap();
    assert!(disabled.installer_args().unwrap().is_empty());
    let http = Settings::parse("custom", "http", "[::1]", 8080).unwrap();
    assert_eq!(
        http.installer_args().unwrap(),
        [
            "-Dhttp.proxyHost=::1",
            "-Dhttp.proxyPort=8080",
            "-Dhttps.proxyHost=::1",
            "-Dhttps.proxyPort=8080",
            "-Dhttp.nonProxyHosts=localhost|127.*|[::1]",
        ]
    );
    assert!(http
        .game_args("launcher", &["-Dhttps.proxyHost=manual".into()])
        .unwrap()
        .is_empty());
}

#[test]
fn c7_endpoint_and_basic_credentials_are_validated_without_echo() {
    for host in [
        "https://proxy.example",
        "user@proxy.example",
        "abc/def",
        "space here",
        "abc:-1",
        "-bad.example",
        "999.1.1.1",
        "127.1",
        "[]",
    ] {
        assert_eq!(
            Settings::parse("custom", "http", host, 8080).err(),
            Some(Error::InvalidHost),
            "{host}"
        );
    }
    assert_eq!(
        Settings::parse("custom", "socks5", "localhost", 8080).err(),
        Some(Error::InvalidScheme)
    );
    assert_eq!(
        Settings::parse("custom", "http", "localhost", 0).err(),
        Some(Error::InvalidPort)
    );
    assert_eq!(
        Credentials::new("fixture:user".into(), "pass".into()).err(),
        Some(Error::InvalidCredentials)
    );
    assert_eq!(
        Credentials::new("fixture-user".into(), "bad\rvalue".into()).err(),
        Some(Error::InvalidCredentials)
    );
    assert_eq!(
        Credentials::new(String::new(), "pass".into()).err(),
        Some(Error::InvalidCredentials)
    );
    assert_eq!(
        Settings::parse("custom", " HTTPS ", "PROXY.EXAMPLE", 8443).err(),
        Some(Error::InvalidScheme)
    );
}

#[test]
fn c7_credentials_do_not_follow_endpoint_changes() {
    let a = Settings::parse("custom", "https", "PROXY.EXAMPLE", 8443).unwrap();
    let same = Settings::parse("custom", "https", "proxy.example", 8443).unwrap();
    let other_scheme = Settings::parse("custom", "http", "proxy.example", 8443).unwrap();
    let other_port = Settings::parse("custom", "https", "proxy.example", 443).unwrap();
    let other_host = Settings::parse("custom", "https", "proxy-other.example", 8443).unwrap();
    let key = |settings: &Settings| settings.endpoint().unwrap().credential_key();
    assert_eq!(key(&a), key(&same));
    assert_ne!(key(&a), key(&other_host));
    assert_ne!(key(&a), key(&other_port));
    assert_ne!(key(&a), key(&other_scheme));
}

fn accept_or_timeout(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                // Windows hands back the listener's non-blocking mode; under load a
                // read could then fail with WouldBlock before the request arrives.
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("proxy fixture got no connection: {error}"),
        }
    }
}

#[test]
fn c7_real_connect_hits_loopback_proxy_and_sends_auth_only_when_configured() {
    for auth in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let settings = Settings::parse("custom", "http", "127.0.0.1", port).unwrap();
        let credentials =
            auth.then(|| Credentials::new("fixture-user".into(), "fixture-pass".into()).unwrap());
        let server = thread::spawn(move || {
            let mut socket = accept_or_timeout(&listener);
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut received = Vec::new();
            let mut byte = [0];
            while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                received.push(byte[0]);
            }
            let code = if auth {
                "502 Bad Gateway"
            } else {
                "407 Proxy Authentication Required"
            };
            write!(socket, "HTTP/1.1 {code}\r\nContent-Length: 0\r\n\r\n").unwrap();
            String::from_utf8(received).unwrap()
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _context = rt.enter();
        let client = settings
            .apply(
                reqwest::Client::builder().timeout(Duration::from_secs(3)),
                credentials.as_ref(),
            )
            .unwrap()
            .build()
            .unwrap();
        let error = rt
            .block_on(client.head("https://proxy-fixture.invalid/probe").send())
            .unwrap_err();
        assert_eq!(
            classify(&error),
            if auth {
                Error::Connection
            } else {
                Error::Authentication
            }
        );
        // Provider requests surface this code instead of a generic network error.
        assert_eq!(proxy_auth_code(&error).as_deref(), (!auth).then_some("proxy.authentication"));
        let request = server.join().unwrap();
        assert!(request.starts_with("CONNECT proxy-fixture.invalid:443 HTTP/1.1\r\n"));
        let mut actual = request.lines().filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("proxy-authorization").then(|| value.trim())
        });
        if auth {
            use base64::Engine as _;
            let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD
                .encode("fixture-user:fixture-pass"));
            assert!(actual.next() == Some(expected.as_str()), "proxy auth did not match configured fixture");
        }
        assert!(actual.next().is_none(), "unexpected additional proxy auth header");
    }
}

#[test]
fn c7_none_connects_directly_to_loopback_without_forwarding_credentials() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/probe",
        listener.local_addr().unwrap().port()
    );
    let server = thread::spawn(move || {
        let mut socket = accept_or_timeout(&listener);
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut received = Vec::new();
        let mut byte = [0];
        while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            received.push(byte[0]);
        }
        socket
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .unwrap();
        String::from_utf8(received).unwrap()
    });
    let settings = Settings::parse("none", "http", "", 0).unwrap();
    let credentials = Credentials::new("fixture-user".into(), "fixture-pass".into()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _context = rt.enter();
    let client = settings
        .apply(
            reqwest::Client::builder().timeout(Duration::from_secs(3)),
            Some(&credentials),
        )
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(rt.block_on(client.head(url).send()).unwrap().status(), 204);
    let request = server.join().unwrap();
    assert!(request.starts_with("HEAD /probe HTTP/1.1\r\n"));
    assert!(!request.to_ascii_lowercase().contains("proxy-authorization"));
}

#[cfg(windows)]
#[test]
fn c7_proxy_credentials_are_dpapi_protected_and_bound_to_the_saved_endpoint() {
    use crate::staging::StagingDirectory;
    let directory = StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/c7-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let same = Settings::parse("custom", "https", "Proxy.Example", 8443).unwrap();
    let changed = Settings::parse("custom", "https", "Proxy.Example", 443).unwrap();
    let user = "c7-unique-fixture-username";
    let password = "c7-unique-fixture-password";
    assert_eq!(
        store_endpoint_credentials(
            directory.path(),
            &same,
            &changed,
            user.into(),
            password.into()
        ),
        Err(Error::SaveEndpointFirst)
    );
    assert!(!directory.path().join("secrets").exists());
    assert!(store_endpoint_credentials(
        directory.path(),
        &same,
        &same,
        user.into(),
        password.into()
    )
    .unwrap());
    let encrypted: Vec<_> = std::fs::read_dir(directory.path().join("secrets"))
        .unwrap()
        .collect();
    assert_eq!(encrypted.len(), 1);
    let file = encrypted.into_iter().next().unwrap().unwrap().path();
    assert_eq!(file.extension().unwrap(), "dpapi");
    let ciphertext = std::fs::read(&file).unwrap();
    assert!(!ciphertext
        .windows(user.len())
        .any(|bytes| bytes == user.as_bytes()));
    assert!(!ciphertext
        .windows(password.len())
        .any(|bytes| bytes == password.as_bytes()));
    let recovered = get_credentials(directory.path(), same.endpoint().unwrap())
        .unwrap()
        .unwrap();
    assert!(recovered.username == user && recovered.password == password);
    assert!(
        get_credentials(directory.path(), changed.endpoint().unwrap())
            .unwrap()
            .is_none()
    );
    std::fs::write(&file, b"fixture-corrupt-encrypted-record").unwrap();
    assert!(matches!(
        get_credentials(directory.path(), same.endpoint().unwrap()),
        Err(Error::InvalidCredentials)
    ));
    assert!(!store_endpoint_credentials(
        directory.path(),
        &same,
        &same,
        String::new(),
        String::new()
    )
    .unwrap());
    assert!(get_credentials(directory.path(), same.endpoint().unwrap())
        .unwrap()
        .is_none());
}

#[test]
fn c7_new_provider_client_uses_saved_endpoint_without_mutating_existing_client() {
    use crate::models::{Config, Persisted};
    use crate::state::LauncherState;
    let tmp = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/network-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    fn proxy() -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let worker = thread::spawn(move || {
            let mut socket = accept_or_timeout(&listener);
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut received = Vec::new();
            let mut byte = [0];
            while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                received.push(byte[0]);
            }
            socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n").unwrap();
            String::from_utf8(received).unwrap()
        });
        (port, worker)
    }
    let (port_a, a) = proxy();
    let (port_b, b) = proxy();
    let config = Config {
        game_directory: tmp.path().join("isolated-game").to_string_lossy().into_owned(),
        proxy_mode: "custom".into(),
        proxy_scheme: "http".into(),
        proxy_host: "127.0.0.1".into(),
        proxy_port: port_a,
        ..Config::default()
    };
    let state = LauncherState::test_fixture(tmp.path().to_path_buf(), Persisted {
        config: config.clone(), ..Persisted::default()
    }, crate::storage::test_client());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _context = rt.enter();
    let before = crate::modrinth_api::client(&state, false).unwrap();
    let mut next = config;
    next.proxy_port = port_b;
    let saved = crate::settings::save_config_inner(&state, next).unwrap();
    assert_eq!(saved.proxy_port, port_b);
    let after = crate::modrinth_api::client(&state, false).unwrap();
    for (client, fixture) in [(&before, "before"), (&after, "after")] {
        let response = rt.block_on(client.head(format!("https://{fixture}.invalid/probe"))
            .timeout(Duration::from_secs(2)).send());
        assert!(response.is_err(), "proxy fixture must close the tunnel");
    }
    assert!(a.join().unwrap().starts_with("CONNECT before.invalid:443 HTTP/1.1\r\n"));
    assert!(b.join().unwrap().starts_with("CONNECT after.invalid:443 HTTP/1.1\r\n"));
}

/// A record that outlived its address (its deletion failed when a save moved
/// to another address) is never sent again: not by a test of that address,
/// and not after the address is saved once more.
#[cfg(windows)]
#[test]
fn abandoned_proxy_credentials_are_never_reused() {
    use crate::models::{Config, Persisted};
    use crate::state::LauncherState;
    fn proxy() -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let worker = thread::spawn(move || {
            let mut socket = accept_or_timeout(&listener);
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut received = Vec::new();
            let mut byte = [0];
            while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                received.push(byte[0]);
            }
            socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n").unwrap();
            String::from_utf8(received).unwrap()
        });
        (port, worker)
    }
    let record = "{\"username\":\"fixture-user\",\"password\":\"fixture-pass\"}";
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for saved_here in [true, false] {
        let tmp = crate::staging::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/network-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let (port, server) = proxy();
        let config = Config {
            game_directory: tmp.path().join("isolated-game").to_string_lossy().into_owned(),
            proxy_mode: "custom".into(),
            proxy_scheme: "http".into(),
            proxy_host: if saved_here { "127.0.0.1".into() } else { "saved.example.invalid".into() },
            proxy_port: if saved_here { port } else { 8080 },
            ..Config::default()
        };
        let state = LauncherState::test_fixture(tmp.path().to_path_buf(), Persisted {
            config: config.clone(), ..Persisted::default()
        }, crate::storage::test_client());
        let old = Settings::parse("custom", "http", "127.0.0.1", port).unwrap();
        let key = old.endpoint().unwrap().credential_key();
        crate::secrets::save_service_secret(&state.data_dir, &key, record).unwrap();
        let result = rt.block_on(test_proxy_connection_inner(&state, "custom", "http", "127.0.0.1", port));
        assert!(result.is_err());
        let request = server.join().unwrap();
        assert!(request.starts_with("CONNECT "), "{saved_here}");
        assert_eq!(request.to_ascii_lowercase().contains("proxy-authorization"), saved_here);
        if !saved_here {
            // Saving the old address again does not bring its record back.
            let mut again = config;
            again.proxy_host = "127.0.0.1".into();
            again.proxy_port = port;
            crate::settings::save_config_inner(&state, again).unwrap();
            assert!(crate::secrets::load_service_secret(&state.data_dir, &key).unwrap().is_none());
        }
    }
}

/// Every file under `root`, for a byte search of secrets.
fn files_below(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path)
            } else {
                found.push(path)
            }
        }
    }
    found
}

#[cfg(windows)]
#[test]
fn c7_credentials_never_reach_state_ipc_or_java_arguments() {
    use crate::models::{Config, Persisted};
    use crate::state::LauncherState;
    let dir = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/c7-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let profile = dir.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    // Distinctive values, assembled at runtime so no literal sample sits in the source.
    let user = format!("c7-zz-{}-user", 90 + 1);
    let pass = format!("c7-zz-{}-pass", 90 + 1);
    let config = Config {
        game_directory: dir.path().join("game").to_string_lossy().into_owned(),
        proxy_mode: "custom".into(),
        proxy_scheme: "http".into(),
        proxy_host: "127.0.0.1".into(),
        proxy_port: 18080,
        game_proxy_mode: "launcher".into(),
        ..Config::default()
    };
    let state = LauncherState::test_fixture(profile.clone(), Persisted::default(), crate::storage::test_client());
    crate::settings::save_config_inner(&state, config).unwrap();
    assert!(set_proxy_credentials_inner(&state, "custom", "http", "127.0.0.1", 18080, user.clone(), pass.clone()).unwrap());
    let status = crate::auth_commands::service_status_for(&state).unwrap();
    assert_eq!(status["proxyCredentialsConfigured"], true);

    let saved = state.snapshot().unwrap();
    let settings = Settings::from_config(&saved.config).unwrap();
    let mut texts = vec![
        serde_json::to_string(&status).unwrap(),
        serde_json::to_string(&saved.config).unwrap(),
        serde_json::to_string(&saved).unwrap(),
        settings.installer_args().unwrap().join("\n"),
        settings.game_args("launcher", &[]).unwrap().join("\n"),
    ];
    let files = files_below(&profile);
    assert!(files.iter().any(|file| file.file_name().is_some_and(|name| name == "state.json")));
    for file in files {
        // The profile lock is held open by the state and carries no data.
        if file.file_name().is_some_and(|name| name == crate::state::PROFILE_LOCK) {
            continue;
        }
        let bytes = std::fs::read(&file).unwrap();
        texts.push(String::from_utf8_lossy(&bytes).into_owned());
        let wide: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        texts.push(String::from_utf16_lossy(&wide));
    }
    for text in &texts {
        assert!(!text.contains(&user) && !text.contains(&pass), "a credential leaked into {text:.120}");
    }

    assert!(!set_proxy_credentials_inner(&state, "custom", "http", "127.0.0.1", 18080, String::new(), String::new()).unwrap());
    let cleared = crate::auth_commands::service_status_for(&state).unwrap();
    assert_eq!(cleared["proxyCredentialsConfigured"], false);
    drop(state);
}

/// Runs inside a child test process only (see `run_proxy_env_child`); in an
/// ordinary run it returns at once. The child gets proxy environment
/// variables that the parent test process must not set on itself.
#[test]
fn c7_proxy_env_child_probe() {
    let Ok(mode) = std::env::var("VOXELIGHT_C7_PROXY_CHILD") else {
        return;
    };
    let port: u16 = std::env::var("VOXELIGHT_C7_TARGET_PORT").unwrap().parse().unwrap();
    let settings = Settings::parse(&mode, "http", "", 0).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _context = rt.enter();
    let builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .resolve("direct.invalid", std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    let client = settings.apply(builder, None).unwrap().build().unwrap();
    let response = rt
        .block_on(client.get(format!("http://direct.invalid:{port}/probe")).send())
        .unwrap();
    assert_eq!(response.status(), 204);
}

fn serve_once(
    listener: TcpListener,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> thread::JoinHandle<Option<String>> {
    thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut received = Vec::new();
                    let mut byte = [0];
                    while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
                        socket.read_exact(&mut byte).unwrap();
                        received.push(byte[0]);
                    }
                    socket.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
                    return Some(String::from_utf8(received).unwrap());
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if done.load(std::sync::atomic::Ordering::SeqCst) || std::time::Instant::now() > deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("fixture listener failed: {error}"),
            }
        }
    })
}

/// (request seen by the direct target, request seen by the proxy, target port)
fn run_proxy_env_child(mode: &str) -> (Option<String>, Option<String>, u16) {
    let direct = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = direct.local_addr().unwrap().port();
    let proxy_url = format!("http://127.0.0.1:{}", proxy.local_addr().unwrap().port());
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen_direct = serve_once(direct, done.clone());
    let seen_proxy = serve_once(proxy, done.clone());
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["network::tests::c7_proxy_env_child_probe", "--exact", "--nocapture", "--test-threads=1"])
        .env("VOXELIGHT_C7_PROXY_CHILD", mode)
        .env("VOXELIGHT_C7_TARGET_PORT", port.to_string())
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env("http_proxy", &proxy_url)
        // A non-empty list that matches nothing: an empty one would let reqwest
        // fall back to the Windows registry bypass list of this machine.
        // (Windows env keys are case-insensitive, so set it once only.)
        .env("NO_PROXY", "c7-unused.invalid")
        .output()
        .unwrap();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    let (direct, proxy) = (seen_direct.join().unwrap(), seen_proxy.join().unwrap());
    let log = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "child probe failed for {mode}: {log}");
    assert!(log.contains("1 passed"), "the child ran the probe: {log}");
    (direct, proxy, port)
}

#[test]
fn c7_none_ignores_proxy_env_in_subprocess() {
    let (direct, proxy, _) = run_proxy_env_child("none");
    assert!(direct.unwrap().starts_with("GET /probe HTTP/1.1\r\n"));
    assert!(proxy.is_none(), "'none' must not use the proxy from the environment");
}

#[test]
fn c7_system_follows_proxy_env_in_subprocess() {
    let (direct, proxy, port) = run_proxy_env_child("system");
    assert!(direct.is_none(), "'system' must not bypass the environment proxy");
    let request = proxy.unwrap();
    assert!(
        request.starts_with(&format!("GET http://direct.invalid:{port}/probe HTTP/1.1\r\n")),
        "{request}"
    );
}

#[test]
fn local_proxy_parsers_strip_credentials_and_handle_windows_formats() {
    assert_eq!(
        parse_windows_proxy_server("127.0.0.1:7890").map(|e| e.url()),
        Some("http://127.0.0.1:7890".into())
    );
    assert_eq!(
        parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7897;socks=127.0.0.1:7891")
            .map(|e| e.url()),
        Some("http://127.0.0.1:7897".into())
    );
    assert_eq!(
        parse_proxy_uri("http://secret-user:secret-pass@127.0.0.1:8080/path").map(|e| e.url()),
        Some("http://127.0.0.1:8080".into())
    );
    assert!(parse_proxy_uri("socks5://127.0.0.1:1080").is_none());
    assert_eq!(
        sanitize_pac_url("http://user:pass@127.0.0.1:7890/proxy.pac?token=secret"),
        Some("http://127.0.0.1:7890/proxy.pac".into())
    );
    let env = detect_env_proxies(|key| match key {
        "HTTPS_PROXY" => Some("http://user:pass@127.0.0.1:7897".into()),
        "HTTP_PROXY" => Some("127.0.0.1:7890".into()),
        _ => None,
    });
    assert_eq!(env.len(), 2);
    assert_eq!(env[0].url, "http://127.0.0.1:7897");
    assert!(!env[0].url.contains("secret") && !env[0].url.contains("user"));
    assert_eq!(env[1].url, "http://127.0.0.1:7890");
}

#[test]
fn probe_local_http_proxy_accepts_http_proxy_and_rejects_non_http_listener() {
    // One listener that answers like a forward proxy.
    let http_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let http_port = http_listener.local_addr().unwrap().port();
    let http_worker = thread::spawn(move || {
        let mut socket = accept_or_timeout(&http_listener);
        let mut buf = [0u8; 256];
        let n = socket.read(&mut buf).unwrap_or(0);
        assert!(
            buf[..n].starts_with(b"CONNECT 127.0.0.1:1 HTTP/1.1\r\n"),
            "the probe must use CONNECT, not an absolute-form HEAD: {}",
            String::from_utf8_lossy(&buf[..n])
        );
        let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
    });

    // A plain origin server (for example Jupyter on 8888) answers the
    // absolute-form request too, but it is not a proxy.
    let web_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let web_port = web_listener.local_addr().unwrap().port();
    let web_worker = thread::spawn(move || {
        let mut socket = accept_or_timeout(&web_listener);
        let mut buf = [0u8; 256];
        let _ = socket.read(&mut buf);
        let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    });

    let non_http_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let non_http_port = non_http_listener.local_addr().unwrap().port();
    let non_http_worker = thread::spawn(move || {
        let mut socket = accept_or_timeout(&non_http_listener);
        let mut buf = [0u8; 256];
        let _ = socket.read(&mut buf);
        let _ = socket.write_all(b"\x05\x00SOCKS");
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let detected = rt.block_on(probe_local_http_proxy(http_port));
    let web_rejected = rt.block_on(probe_local_http_proxy(web_port));
    let rejected = rt.block_on(probe_local_http_proxy(non_http_port));
    http_worker.join().unwrap();
    web_worker.join().unwrap();
    non_http_worker.join().unwrap();
    assert_eq!(detected.map(|e| e.url()), Some(format!("http://127.0.0.1:{http_port}")));
    assert!(web_rejected.is_none(), "a plain web server is not a proxy");
    assert!(rejected.is_none());
}

#[test]
fn probe_local_http_proxy_accepts_only_proxy_connect_statuses() {
    for (status, expected) in [
        (200, true),
        (407, true),
        (502, true),
        (503, true),
        (504, true),
        (400, false),
        (403, false),
        (404, false),
        (405, false),
        (501, false),
    ] {
        let reply = format!("HTTP/1.1 {status} .\r\n\r\n");
        assert_eq!(
            proxy_connect_status(reply.as_bytes()),
            Some(status),
            "the wire status is parsed"
        );
        // The parser and the accepted set are separate so a future status
        // cannot silently widen what is treated as a proxy.
        assert_eq!(
            proxy_connect_status_is_proxy(status),
            expected,
            "status {status}"
        );
    }
    assert_eq!(proxy_connect_status(b"\x05\x00SOCKS"), None);
    assert_eq!(proxy_connect_status(b"HTTP/2 200\r\n\r\n"), None);
    assert_eq!(proxy_connect_status(b"HTTP/1.1 20\r\n\r\n"), None);
}
