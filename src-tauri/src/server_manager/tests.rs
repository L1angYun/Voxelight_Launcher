use crate::{
    process_identity as process,
    server_exit::{ChildExit, EXIT_QUERY_RETRIES, ExitOutcome, ExitQuery, cleanup_spawned_child, wait_for_child_exit},
    server_manager::*, server_properties::read_property_text,
};

#[test]
fn c7_server_proxy_follows_the_global_game_mode_and_refuses_tls() {
    let mut config = crate::models::Config::default();
    assert_eq!(server_proxy_args(&config).unwrap(), ["-Djava.net.useSystemProxies=true"], "System is the default");
    config.game_proxy_mode = "off".into();
    assert!(server_proxy_args(&config).unwrap().is_empty(), "Off keeps the old command line");
    config.proxy_mode = "custom".into();
    config.proxy_scheme = "http".into();
    config.proxy_host = "proxy.example.invalid".into();
    config.proxy_port = 8080;
    assert!(server_proxy_args(&config).unwrap().is_empty());
    config.game_proxy_mode = "launcher".into();
    let args = server_proxy_args(&config).unwrap();
    assert!(args.contains(&"-Dhttp.proxyHost=proxy.example.invalid".to_owned()), "{args:?}");
    config.proxy_scheme = "https".into();
    assert_eq!(server_proxy_args(&config).unwrap_err(), "proxy.tlsInheritance");
    config.game_proxy_mode = "system".into();
    assert_eq!(server_proxy_args(&config).unwrap(), ["-Djava.net.useSystemProxies=true"]);
}

fn definition() -> ServerDefinition {
    ServerDefinition {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Fixture only".into(),
        version_id: "1.21.4".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        settings: ServerSettings::default(),
        eula_accepted: false,
        eula_accepted_at: None,
        jar_sha1: None,
        java_major: None,
        install_error: None,
        source: ServerSource::Vanilla,
        jar: None,
        args_file: None,
        software: None,
    }
}

#[test]
fn failed_install_returns_the_saved_server_for_retry() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let registry = ServerRegistry::default();
    let value = definition();
    let pending = StagingDirectory::create(server_directory(&state, &value.id).unwrap()).unwrap();
    atomic_write(pending.path(), "server.properties", update_properties("", &value.settings).as_bytes()).unwrap();
    let result = finish_server_creation(&state, &registry, value, pending, Err("offline".into()));
    let servers = list_managed_servers_inner(&state, &registry).unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].error.as_deref(), Some("offline"));
    let saved = result.unwrap();
    assert_eq!(saved.id, servers[0].id);
    assert_eq!(saved.error.as_deref(), Some("offline"));
    assert!(!saved.installed && !saved.eula_accepted);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsaved_server_leaves_no_directory_for_retry() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let registry = ServerRegistry::default();
    let value = definition();
    let dir = server_directory(&state, &value.id).unwrap();
    let pending = StagingDirectory::create(dir.clone()).unwrap();
    fs::create_dir(dir.join("server.json")).unwrap();
    let result = finish_server_creation(&state, &registry, value, pending, Err("offline".into()));
    assert!(result.is_err());
    assert!(!dir.exists());
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn v2_an_imported_server_runs_its_own_jar_and_never_the_vanilla_install() {
    let settings = ServerSettings::default();
    let mut value = definition();
    assert_eq!(launch_args(&value, &settings).unwrap(), ["-Xms512M", "-Xmx2048M", "-jar", "server.jar", "nogui"]);
    value.source = ServerSource::Imported;
    value.jar = Some("paper-1.21.4-123.jar".into());
    assert_eq!(launch_args(&value, &settings).unwrap(), ["-Xms512M", "-Xmx2048M", "-jar", "paper-1.21.4-123.jar", "nogui"]);
    for jar in [None, Some("../paper.jar"), Some("plugins/paper.jar"), Some("paper.zip"), Some("con.jar"), Some("@paper.jar"), Some("-paper.jar")] {
        value.jar = jar.map(Into::into);
        assert!(launch_args(&value, &settings).is_err(), "{jar:?}");
    }
    // The imported branch reads only the version's metadata, to choose Java.
    let source = crate::storage::executable_source(include_str!("../server_manager.rs"));
    let start = source.split_once("async fn start_managed_server_inner(").unwrap().1.split_once("
}").unwrap().0;
    // The whole imported arm, up to the end of the match.
    let imported = start.split_once("ServerSource::Imported =>").expect("an imported branch").1;
    let imported = imported.split_once("\n        };").expect("the end of the match").0;
    assert!(imported.contains("version_profiles::official_metadata("), "{imported}");
    assert!(!imported.contains("install_jar("), "{imported}");
    assert!(start.split_once("ServerSource::Vanilla =>").unwrap().1.split_once(',').unwrap().0.contains("install_jar("));
    assert!(start.contains("launch_args_in_dir(&definition, &settings, &dir)?"));
}

#[test]
fn args_file_server_launches_validated_tokens_and_spills_long_command_lines() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/server-manager-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let rel = "libraries/net/neoforged/neoforge/21.1.77/win_args.txt";
    let args_path = root.join(rel);
    fs::create_dir_all(args_path.parent().unwrap()).unwrap();
    fs::write(
        &args_path,
        "# NeoForge generated args\n-DlibraryDirectory=libraries\n-p libraries/cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar\n--add-modules ALL-MODULE-PATH\ncpw.mods.bootstraplauncher.BootstrapLauncher\n--launchTarget forge_server\n--fml.neoForgeVersion 21.1.77\n--fml.mcVersion 1.21.1\n",
    )
    .unwrap();

    let settings = ServerSettings::default();
    let mut value = definition();
    value.source = ServerSource::Imported;
    value.args_file = Some(rel.into());
    value.software = Some("NeoForge".into());

    let (args, port) = launch_args_in_dir(&value, &settings, &root).unwrap();
    assert_eq!(port, settings.port);
    assert_eq!(args[0], "-Xms512M");
    assert_eq!(args[1], "-Xmx2048M");
    assert!(args.contains(&"cpw.mods.bootstraplauncher.BootstrapLauncher".to_string()));
    assert_eq!(args.last().map(String::as_str), Some("nogui"));

    fs::write(&args_path, "cpw.mods.bootstraplauncher.BootstrapLauncher\n--port 25574\n").unwrap();
    assert_eq!(launch_args_in_dir(&value, &settings, &root).unwrap().1, 25574);

    // Long module path (> 16 KiB) spills into launcher-owned @.launcher-args.txt.
    let long_mp = (0..350)
        .map(|i| format!("libraries/org/example/mod-{i:03}/1.0/mod-{i:03}-1.0.jar"))
        .collect::<Vec<_>>()
        .join(";");
    fs::write(
        &args_path,
        format!("-p {long_mp}\ncpw.mods.bootstraplauncher.BootstrapLauncher\n--launchTarget forge_server\n--port=25575\n"),
    )
    .unwrap();
    let (spilled, port) = launch_args_in_dir(&value, &settings, &root).unwrap();
    assert_eq!(port, 25575);
    assert_eq!(spilled, ["-Xms512M", "-Xmx2048M", "@.launcher-args.txt", "nogui"]);
    let written = fs::read_to_string(root.join(".launcher-args.txt")).unwrap();
    assert!(written.contains("cpw.mods.bootstraplauncher.BootstrapLauncher"));

    // Post-import tampering with a dangerous JVM flag is caught at launch time.
    fs::write(&args_path, "-javaagent:evil.jar\ncpw.mods.bootstraplauncher.BootstrapLauncher\n").unwrap();
    let err = launch_args_in_dir(&value, &settings, &root).unwrap_err();
    assert_eq!(crate::errors::expected(err).code, "server.importArgsInvalid");

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn running_bindings_use_startup_properties_and_respect_wildcards() {
    let dir = fixture_directory();
    let state = LauncherState::test_fixture(dir.clone(), Default::default(), crate::storage::test_client());
    let registry = ServerRegistry::default();
    let id = "fixture";
    let base = ServerSettings::default();
    let settings = settings_from_properties("server-port=25570\nserver-ip=127.0.0.1", &base).unwrap();
    registry.fixture_alive(id);
    {
        let mut processes = registry.processes.lock().unwrap();
        let entry = Arc::get_mut(processes.get_mut(id).unwrap()).unwrap();
        entry.binding = server_binding(&settings, settings.port);
    }
    let used = |host: &str, port| {
        let settings = ServerSettings { bind_address: host.into(), ..Default::default() };
        registry.binding_in_use(&state, server_binding(&settings, port)).unwrap()
    };
    assert!(!used("", base.port));
    assert!(!used("192.168.1.10", 25570));
    for address in ["127.0.0.1", "", "0.0.0.0", "::", "0:0:0:0:0:0:0:0"] {
        assert!(used(address, 25570), "{address}");
    }
    registry.process(id).unwrap().unwrap().alive.store(false, Ordering::SeqCst);
    assert!(!used("", 25570));
    drop(state);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn v2_older_server_records_read_as_vanilla() {
    let mut record = serde_json::to_value(definition()).unwrap();
    for key in ["source", "jar", "software"] {
        record.as_object_mut().unwrap().remove(key);
    }
    let read: ServerDefinition = serde_json::from_value(record).unwrap();
    assert_eq!((read.source, read.jar, read.software), (ServerSource::Vanilla, None, None));
}
fn fixture_directory() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/server-manager-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    root
}
fn cleanup(dir: &Path) {
    for name in [
        "server.json",
        "server.properties",
        "eula.txt",
        "launcher-console.jsonl",
        "launcher-console.previous.jsonl",
    ] {
        let path = dir.join(name);
        if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
    // Windows may keep the last deleted file pending while another handle closes.
    for _ in 0..20 {
        match fs::remove_dir(dir) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => panic!("{error}"),
        }
    }
    fs::remove_dir(dir).unwrap();
}
fn run<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}
/// How long a fixture process may take. PowerShell alone can need more than
/// ten seconds to start on a busy CI runner. A test goes on as soon as it is ready.
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(60);
async fn wait_for(mut predicate: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + FIXTURE_TIMEOUT;
    while !predicate() {
        assert!(
            std::time::Instant::now() < deadline,
            "fixture process timed out"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[test]
fn installation_does_not_accept_eula_and_start_guard_refuses_missing_consent() {
    let dir = fixture_directory();
    let mut value = definition();
    assert!(require_eula(&value, &dir).unwrap_err().contains("EULA"));
    atomic_write(&dir, "eula.txt", b"eula=false\n").unwrap();
    assert!(require_eula(&value, &dir).is_err());
    value.eula_accepted = true;
    // A stale UI/config marker alone must never bypass the actual eula=false file.
    assert!(require_eula(&value, &dir).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("eula.txt")).unwrap(),
        "eula=false\n"
    );
    cleanup(&dir);
}
fn settings_fixture() -> (PathBuf, LauncherState, ServerDefinition) {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let value = definition();
    let dir = server_directory(&state, &value.id).unwrap();
    fs::create_dir_all(&dir).unwrap();
    save_definition(&dir, &value).unwrap();
    fs::write(dir.join("server.properties"), "server-port=25565\r\n").unwrap();
    (dir, state, value)
}

#[test]
fn server_save_merges_only_edits_and_preserves_unrelated_bytes() {
    run(async {
        let (dir, state, value) = settings_fixture();
        let registry = ServerRegistry::default();
        let base = server_info(&state, &registry, value.clone()).unwrap().settings;
        let text = "# keep\r\nmax-players : 017\nserver-port=25565\r\ndifficulty:1\nx=y\r\nmotd=outside";
        fs::write(dir.join("server.properties"), text).unwrap();
        let draft = ServerSettings { port: 25570, ..base.clone() };
        let saved = update_managed_server_inner(&state, &registry, value.id.clone(), draft, Some(base)).await.unwrap();
        assert_eq!(saved.settings.motd, "outside");
        assert_eq!(saved.settings.max_players, 17);
        assert_eq!(load_definition(&dir).unwrap().settings.max_players, 17);
        let expected = text.replace("25565", "25570");
        assert_eq!(properties(&dir).unwrap(), expected);
        let mut draft = saved.settings;
        draft.max_memory_mb = 4096;
        update_managed_server_inner(&state, &registry, value.id.clone(), draft.clone(), None).await.unwrap();
        assert_eq!(properties(&dir).unwrap(), expected);
        draft.whitelist = true;
        update_managed_server_inner(&state, &registry, value.id, draft, None).await.unwrap();
        assert_eq!(properties(&dir).unwrap(), format!("{expected}\r\nwhite-list=true\r\n"));
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn server_save_conflicts_are_atomic_and_retry_uses_fresh_base() {
    run(async {
        let (dir, state, mut value) = settings_fixture();
        let registry = ServerRegistry::default();
        let base = server_info(&state, &registry, value.clone()).unwrap().settings;
        let draft = ServerSettings { port: 25570, max_memory_mb: 4096, motd: "same".into(), ..base.clone() };
        value.settings.max_memory_mb = 3072;
        save_definition(&dir, &value).unwrap();
        let json = fs::read(dir.join("server.json")).unwrap();
        let text = "server-port=25580\nmotd:same\n";
        fs::write(dir.join("server.properties"), text).unwrap();
        let result = update_managed_server_inner(&state, &registry, value.id.clone(), draft.clone(), Some(base)).await;
        let error = expected(result.err().expect("conflicting save succeeded"));
        assert_eq!(error.code, "server.settingsConflict");
        assert_eq!(error.params["fields"], serde_json::json!(["port", "maxMemoryMb"]));
        assert_eq!(fs::read(dir.join("server.json")).unwrap(), json);
        assert_eq!(properties(&dir).unwrap(), text);
        let fresh = server_info(&state, &registry, value.clone()).unwrap().settings;
        update_managed_server_inner(&state, &registry, value.id, draft, Some(fresh)).await.unwrap();
        assert_eq!(properties(&dir).unwrap(), "server-port=25570\nmotd:same\n");
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn server_save_refuses_invalid_properties() {
    run(async {
        let (dir, state, value) = settings_fixture();
        for bytes in [b"server-port=oops".as_slice(), b"\xff"] {
            fs::write(dir.join("server.properties"), bytes).unwrap();
            let result = update_managed_server_inner(&state, &ServerRegistry::default(), value.id.clone(), value.settings.clone(), None).await;
            assert!(result.is_err(), "invalid properties were overwritten");
            assert_eq!(fs::read(dir.join("server.properties")).unwrap(), bytes);
        }
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

fn interrupt_settings(dir: &Path, mut value: ServerDefinition, step: &'static str) {
    value.settings.port = 25570;
    value.settings.max_memory_mb = 4096;
    crate::test_points::hook(dir, step, || panic!("interrupted save"));
    assert!(std::panic::catch_unwind(|| save_settings(dir, &value.settings, None)).is_err());
}

#[test]
fn server_save_recovers_each_interruption_on_fresh_list() {
    for step in ["settings-properties", "settings-intent", "settings-json"] {
        let (dir, state, value) = settings_fixture();
        if step == "settings-intent" {
            fs::remove_file(dir.join("server.properties")).unwrap();
        }
        interrupt_settings(&dir, value, step);
        let servers = list_managed_servers_inner(&state, &ServerRegistry::default()).unwrap();
        let settings = &servers[0].settings;
        assert_eq!((settings.port, settings.max_memory_mb), (25570, 4096), "{step}");
        assert_eq!(load_definition(&dir).unwrap().settings.port, 25570);
        if step == "settings-intent" {
            assert_eq!(properties(&dir).unwrap().lines().count(), 9);
        }
        assert!(!dir.join(".launcher-settings.pending").exists());
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn server_save_recovery_preserves_external_edits() {
    let (dir, state, value) = settings_fixture();
    interrupt_settings(&dir, value.clone(), "settings-properties");
    let pending = dir.join(".launcher-settings.pending");
    let edited = "server-port=25599\ndifficulty=normal\n";
    fs::write(dir.join("server.properties"), edited).unwrap();
    let registry = ServerRegistry::default();
    // The edited file stays, the other one is finished, and the server can start.
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    assert_ne!(listed[0].error.as_deref(), Some("server.settingsRecovery"));
    assert_eq!((listed[0].settings.port, listed[0].settings.max_memory_mb), (25599, 4096));
    assert_eq!(properties(&dir).unwrap(), edited);
    assert!(!pending.exists());
    // The other way round: server.json was changed, server.properties was not.
    fs::write(dir.join("server.properties"), "server-port=25565\r\n# mine\r\n").unwrap();
    save_definition(&dir, &value).unwrap();
    interrupt_settings(&dir, value.clone(), "settings-intent");
    let mut outside = value.clone();
    outside.settings.max_memory_mb = 3072;
    save_definition(&dir, &outside).unwrap();
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    assert_eq!((listed[0].settings.port, listed[0].settings.max_memory_mb), (25570, 3072));
    assert_eq!(properties(&dir).unwrap(), "server-port=25570\r\n# mine\r\ndifficulty=normal\r\n");
    assert!(!pending.exists());
    // A line that has nothing to do with the save keeps none of it back.
    fs::write(dir.join("server.properties"), "server-port=25565\r\n").unwrap();
    save_definition(&dir, &value).unwrap();
    interrupt_settings(&dir, value.clone(), "settings-intent");
    fs::write(dir.join("server.properties"), "server-port=25565\r\n# mine\r\nmax-players=7\r\n").unwrap();
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    let settings = &listed[0].settings;
    assert_eq!((settings.port, settings.max_players, settings.max_memory_mb), (25570, 7, 4096));
    assert_eq!(properties(&dir).unwrap(), "server-port=25570\r\n# mine\r\nmax-players=7\r\ndifficulty=normal\r\n");
    // A program that saves in the last moment wins, and the save is finished after it.
    fs::write(dir.join("server.properties"), "server-port=25565\r\n").unwrap();
    save_definition(&dir, &value).unwrap();
    interrupt_settings(&dir, value.clone(), "settings-intent");
    let file = dir.join("server.properties");
    crate::test_points::hook(&dir, "settings-recovery", move || fs::write(file, "server-port=25565\r\nmotd=late\r\n").unwrap());
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    assert_eq!(listed[0].error.as_deref(), Some("server.settingsRecovery"));
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    let settings = &listed[0].settings;
    assert_eq!((settings.port, settings.motd.as_str(), settings.max_memory_mb), (25570, "late", 4096));
    // A new name in server.json is no reason to leave the memory behind.
    fs::write(dir.join("server.properties"), "server-port=25565\r\n").unwrap();
    save_definition(&dir, &value).unwrap();
    interrupt_settings(&dir, value.clone(), "settings-properties");
    save_definition(&dir, &ServerDefinition { name: "Renamed".into(), ..value.clone() }).unwrap();
    list_managed_servers_inner(&state, &registry).unwrap();
    let saved = load_definition(&dir).unwrap();
    assert_eq!((saved.name.as_str(), saved.settings.port, saved.settings.max_memory_mb), ("Renamed", 25570, 4096));
    fs::write(dir.join("server.properties"), "server-port=25565\r\n# mine\r\n").unwrap();
    let mut next = value;
    next.settings.motd = "changed".into();
    interrupt_settings(&dir, next, "settings-json");
    fs::write(dir.join("server.properties"), "server-port=25565\r\n# mine\r\n").unwrap();
    list_managed_servers_inner(&state, &registry).unwrap();
    assert_eq!(properties(&dir).unwrap(), "server-port=25565\r\n# mine\r\n", "a later edit wins over a finished save");
    assert!(!pending.exists());
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

/// One file is replaced in one step, so nothing of it can be left to finish.
#[test]
fn a_save_that_changes_one_file_leaves_no_record() {
    let (dir, state, value) = settings_fixture();
    let settings = settings_from_properties(&properties(&dir).unwrap(), &value.settings).unwrap();
    save_settings(&dir, &settings, None).unwrap();
    let text = properties(&dir).unwrap();
    crate::test_points::hook(&dir, "settings-intent", || panic!("interrupted save"));
    let next = ServerSettings { max_memory_mb: 4096, ..settings };
    assert!(std::panic::catch_unwind(|| save_settings(&dir, &next, None)).is_err());
    assert!(!dir.join(".launcher-settings.pending").exists());
    save_settings(&dir, &next, None).unwrap();
    assert_eq!((load_definition(&dir).unwrap().settings.max_memory_mb, properties(&dir).unwrap()), (4096, text));
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

/// A record that was changed but still reads well must not set a memory nobody chose.
#[test]
fn a_changed_settings_record_is_not_followed() {
    let (dir, state, value) = settings_fixture();
    interrupt_settings(&dir, value.clone(), "settings-properties");
    let pending = dir.join(".launcher-settings.pending");
    let record = fs::read_to_string(&pending).unwrap();
    assert!(record.contains(":4096"));
    fs::write(&pending, record.replace(":4096", ":8192")).unwrap();
    let listed = list_managed_servers_inner(&state, &ServerRegistry::default()).unwrap();
    assert_eq!(listed[0].settings.max_memory_mb, value.settings.max_memory_mb);
    assert!(!pending.exists());
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_unreadable_settings_record_never_keeps_a_server_from_its_files() {
    run(async {
        let (dir, state, value) = settings_fixture();
        let registry = ServerRegistry::default();
        let pending = dir.join(".launcher-settings.pending");
        let files = || (fs::read(dir.join("server.properties")).unwrap(), fs::read(dir.join("server.json")).unwrap());
        let before = files();
        for damaged in [b"{}".to_vec(), vec![b' '; 65536]] {
            fs::write(&pending, &damaged).unwrap();
            let listed = list_managed_servers_inner(&state, &registry).unwrap();
            assert_ne!(listed[0].error.as_deref(), Some("server.settingsRecovery"));
            assert!(!pending.exists());
            assert!(files() == before);
            fs::write(&pending, damaged).unwrap();
            set_managed_server_eula_inner(&state, &registry, value.id.clone(), true).await.unwrap();
            set_managed_server_eula_inner(&state, &registry, value.id.clone(), false).await.unwrap();
        }
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

/// While another program holds server.json, the save stays unfinished, is reported, and is
/// finished as soon as the file is free.
#[cfg(windows)]
#[test]
fn a_held_file_delays_the_end_of_an_interrupted_save() {
    use std::os::windows::fs::OpenOptionsExt;
    let (dir, state, value) = settings_fixture();
    interrupt_settings(&dir, value, "settings-properties");
    let registry = ServerRegistry::default();
    // The other settings file, or the record itself: neither may lose the rest of the save.
    for (file, share) in [("server.json", 1), (".launcher-settings.pending", 4)] {
        let held = fs::OpenOptions::new().read(true).share_mode(share).open(dir.join(file)).unwrap();
        let listed = list_managed_servers_inner(&state, &registry).unwrap();
        assert_eq!((listed[0].status.as_str(), listed[0].error.as_deref()), ("error", Some("server.settingsRecovery")), "{file}");
        drop(held);
    }
    let listed = list_managed_servers_inner(&state, &registry).unwrap();
    assert_eq!((listed[0].settings.port, listed[0].settings.max_memory_mb), (25570, 4096));
    assert!(!dir.join(".launcher-settings.pending").exists());
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn failed_definition_publish_restores_exact_properties_or_absence() {
    let dir = fixture_directory();
    let mut value = definition();
    value.id = dir.file_name().unwrap().to_str().unwrap().into();
    let json = dir.join("server.json");
    use std::os::windows::fs::OpenOptionsExt;
    save_definition(&dir, &value).unwrap();
    value.settings.port = 25570;
    let locked = fs::OpenOptions::new().read(true).share_mode(1).open(&json).unwrap();
    let path = dir.join("server.properties");
    for text in [None, Some(""), Some("# kept\r\nserver-port=25566\r\n")] {
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        assert_eq!(save_settings(&dir, &value.settings, None).unwrap_err(), "无法替换服务端配置");
        assert_eq!(existing_properties(&dir).unwrap().as_deref(), text);
        assert_eq!(crate::parts::file_count(&dir), 1 + usize::from(text.is_some()));
    }
    drop(locked);
    save_settings(&dir, &value.settings, None).unwrap();
    assert!(properties(&dir).unwrap().contains("server-port=25570"));
    assert_eq!(load_definition(&dir).unwrap().settings.port, 25570);
    cleanup(&dir);
}

#[cfg(windows)]
thread_local! {
    static LOCK_EULA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(windows)]
pub(super) fn lock_new_eula(path: &Path, backup: &Path) -> Option<[fs::File; 2]> {
    use std::os::windows::fs::OpenOptionsExt;
    LOCK_EULA.with(|flag| flag.replace(false)).then(|| {
        // Simulate a scanner preventing both rollback and relocation of the original.
        [path, backup].map(|file| fs::OpenOptions::new().read(true).share_mode(1).open(file).unwrap())
    })
}

#[cfg(windows)]
#[test]
fn failed_eula_rollback_reports_the_retained_recovery_file() {
    for previous in [None, Some("# original\r\neula=false\r\n")] {
        let dir = fixture_directory();
        let mut value = definition();
        value.id = dir.file_name().unwrap().to_str().unwrap().into();
        let path = dir.join("eula.txt");
        if let Some(bytes) = previous {
            fs::write(&path, bytes).unwrap();
        }
        save_definition(&dir, &value).unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let config = fs::OpenOptions::new().read(true).share_mode(1).open(dir.join("server.json")).unwrap();
        value.eula_accepted = true;
        LOCK_EULA.with(|flag| flag.set(true));
        let error = expected(save_eula(&dir, &value).unwrap_err());
        drop(config);
        assert!(eula_file_accepted(&dir));
        assert_eq!(error.code, "server.eulaNotRestored");
        let recovery = Path::new(error.params["path"].as_str().unwrap());
        assert!(recovery.starts_with(&dir) && recovery.is_file());
        let published = fs::read(&path).unwrap();
        fs::write(&path, "user edit").unwrap();
        assert!(recover_eula(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"user edit");
        assert!(recovery.is_file());
        fs::write(&path, published).unwrap();
        recover_eula(&dir).unwrap();
        assert_eq!(fs::read_to_string(&path).ok().as_deref(), previous);
        assert!(!recovery.exists());
        cleanup(&dir);
    }
}

#[cfg(windows)]
#[test]
fn retained_original_cannot_undo_a_committed_eula_save() {
    let dir = fixture_directory();
    let mut value = definition();
    value.id = dir.file_name().unwrap().to_str().unwrap().into();
    save_definition(&dir, &value).unwrap();
    fs::write(dir.join("eula.txt"), "eula=false\n").unwrap();
    value.eula_accepted = true;
    LOCK_EULA.with(|flag| flag.set(true));
    save_eula(&dir, &value).unwrap();
    let backup = dir.join(".launcher-eula-true.original.staged");
    assert!(backup.exists(), "the scanner should have prevented cleanup");
    recover_eula(&dir).unwrap();
    require_eula(&load_definition(&dir).unwrap(), &dir).unwrap();
    value.eula_accepted = false;
    save_eula(&dir, &value).unwrap();
    assert!(!eula_file_accepted(&dir));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_eula_save_restores_the_previous_eula_file_or_its_absence() {
    let dir = fixture_directory();
    let mut value = definition();
    value.id = dir.file_name().unwrap().to_str().unwrap().into();
    value.eula_accepted = true;
    let json = dir.join("server.json");
    fs::create_dir(&json).unwrap();
    let path = dir.join("eula.txt");
    for text in [None, Some("# kept\r\neula=false\r\n")] {
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        assert!(save_eula(&dir, &value).is_err());
        assert_eq!(fs::read_to_string(&path).ok().as_deref(), text);
        assert!(!eula_file_accepted(&dir));
        assert_eq!(crate::parts::file_count(&dir), 1 + usize::from(text.is_some()));
    }
    fs::remove_dir(json).unwrap();
    save_eula(&dir, &value).unwrap();
    assert!(eula_file_accepted(&dir));
    assert!(load_definition(&dir).unwrap().eula_accepted);
    cleanup(&dir);
}

#[test]
fn missing_properties_use_server_defaults_and_keep_the_launcher_heap() {
    let saved = ServerSettings {
        port: 25580,
        max_players: 8,
        motd: "Saved earlier".into(),
        max_memory_mb: 4096,
        ..ServerSettings::default()
    };
    // The user removed server-port to go back to the standard port.
    let settings = settings_from_properties("max-players=12\n", &saved).unwrap();
    assert_eq!(settings.port, 25565);
    assert_eq!(settings.motd, ServerSettings::default().motd);
    assert_eq!(settings.max_players, 12);
    assert_eq!(settings.max_memory_mb, 4096, "the heap size is not a server property");
    assert_eq!(server_binding(&settings, settings.port).port(), 25565);
}

#[test]
fn missing_difficulty_reads_as_the_vanilla_easy_default() {
    let saved = ServerSettings { difficulty: "easy".into(), ..ServerSettings::default() };
    // The user deleted the difficulty line; the server runs on easy.
    let settings = settings_from_properties("max-players=12\n", &saved).unwrap();
    assert_eq!(settings.difficulty, "easy");
    let rewritten = crate::server_properties::patch_properties("max-players=12\n", Some(&settings), &settings);
    assert_eq!(rewritten, "max-players=12\n");
    let hard = ServerSettings { difficulty: "hard".into(), ..ServerSettings::default() };
    assert_eq!(settings_from_properties("", &hard).unwrap().difficulty, "easy");
}

#[test]
fn imported_args_port_is_the_launch_port_for_connections() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let registry = ServerRegistry::default();
    let mut value = definition();
    let rel = "libraries/net/neoforged/neoforge/21.1.77/win_args.txt";
    value.source = ServerSource::Imported;
    value.args_file = Some(rel.into());
    let dir = server_directory(&state, &value.id).unwrap();
    fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
    save_definition(&dir, &value).unwrap();
    atomic_write(&dir, "server.properties", b"server-port=25565\n").unwrap();
    let shown = |registry: &ServerRegistry| {
        let info = server_info(&state, registry, value.clone()).unwrap();
        assert_eq!(info.settings.port, 25565, "the property stays as written");
        let json = serde_json::to_value(&info).unwrap();
        (json["launchPort"].as_u64(), json["portOverridden"].as_bool())
    };
    fs::write(dir.join(rel), "cpw.mods.bootstraplauncher.BootstrapLauncher\n--port 25574\n").unwrap();
    assert_eq!(shown(&registry), (Some(25574), Some(true)));
    fs::write(dir.join(rel), "cpw.mods.bootstraplauncher.BootstrapLauncher\n").unwrap();
    assert_eq!(shown(&registry), (Some(25565), Some(false)));
    // A running server reports the port it was started with.
    registry.fixture_alive(&value.id);
    {
        let mut processes = registry.processes.lock().unwrap();
        let entry = Arc::get_mut(processes.get_mut(&value.id).unwrap()).unwrap();
        entry.binding = SocketAddr::from(([0, 0, 0, 0], 25580));
    }
    assert_eq!(shown(&registry).0, Some(25580));
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_console_rotation_keeps_the_full_previous_log() {
    let dir = fixture_directory();
    let registry = Arc::new(ServerRegistry::default());
    let current = dir.join("launcher-console.jsonl");
    let previous = dir.join("launcher-console.previous.jsonl");
    for round in 0..300 {
        fs::File::create(&current).unwrap().set_len(LOG_LIMIT + 1).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let writers = ["stdout", "stderr"].map(|stream| {
            let (registry, barrier, dir) = (registry.clone(), barrier.clone(), dir.clone());
            std::thread::spawn(move || {
                barrier.wait();
                registry.log("fixture", &dir, stream, "fixture line", &None);
            })
        });
        for writer in writers {
            writer.join().unwrap();
        }
        assert!(fs::metadata(&previous).unwrap().len() > LOG_LIMIT, "round {round} lost the archive");
        assert_eq!(fs::read_to_string(&current).unwrap().lines().count(), 2, "round {round}");
    }
    cleanup(&dir);
}

#[test]
fn saving_properties_cannot_exceed_the_read_limit() {
    let dir = fixture_directory();
    let mut value = definition();
    value.id = dir.file_name().unwrap().to_str().unwrap().into();
    save_definition(&dir, &value).unwrap();
    let json = fs::read(dir.join("server.json")).unwrap();
    let comment = "#".repeat(MAX_PROPERTIES_BYTES as usize);
    fs::write(dir.join("server.properties"), &comment).unwrap();
    value.settings.port = 25570;
    let error = crate::errors::AppError::from(save_settings(&dir, &value.settings, None).unwrap_err());
    assert_eq!(error.code, "server.propertiesTooLarge");
    assert_eq!(fs::read(dir.join("server.json")).unwrap(), json);
    assert!(properties(&dir).unwrap() == comment);
    cleanup(&dir);
}

#[test]
fn properties_bound_growing_reads_and_reject_non_files() {
    let mut growing = std::io::repeat(b'a').take(2 * MAX_PROPERTIES_BYTES);
    assert_eq!(read_property_text(&mut growing).unwrap_err(), "server.properties 过大");
    assert_eq!(growing.limit(), MAX_PROPERTIES_BYTES - 1);
    let dir = fixture_directory();
    let path = dir.join("server.properties");
    assert_eq!(properties(&dir).unwrap(), "");
    fs::create_dir(&path).unwrap();
    assert!(properties(&dir).is_err());
    fs::remove_dir(&path).unwrap();
    let file = fs::File::create(&path).unwrap();
    file.set_len(MAX_PROPERTIES_BYTES).unwrap();
    assert_eq!(properties(&dir).unwrap().len() as u64, MAX_PROPERTIES_BYTES);
    file.set_len(MAX_PROPERTIES_BYTES + 1).unwrap();
    assert_eq!(properties(&dir).unwrap_err(), "server.properties 过大");
    drop(file);
    cleanup(&dir);
}

#[test]
fn properties_preserve_unknown_keys_and_roundtrip_unicode_without_duplicate_overrides() {
    let mut settings = ServerSettings::default();
    settings.port = 25570;
    settings.max_players = 32;
    settings.whitelist = true;
    settings.motd = " 你好，世界 🌍 ".into();
    let updated=update_properties("# Existing configuration\nserver-port=25565\nserver-port=1234\nspawn-protection=7\nenable-rcon=false\n",&settings);
    assert!(updated.contains("spawn-protection=7"));
    assert!(updated.contains("enable-rcon=false"));
    assert!(updated.contains("# Existing configuration"));
    assert_eq!(updated.matches("server-port=").count(), 1);
    let parsed = settings_from_properties(&updated, &ServerSettings::default()).unwrap();
    assert_eq!(parsed.port, 25570);
    assert_eq!(parsed.max_players, 32);
    assert!(parsed.whitelist);
    assert_eq!(parsed.motd, settings.motd);
    let old =
        settings_from_properties("difficulty=3\ngamemode=1\n", &ServerSettings::default())
            .unwrap();
    assert_eq!(old.difficulty, "hard");
    assert_eq!(old.gamemode, "creative");
}
#[test]
fn properties_commands_and_log_output_enforce_boundaries() {
    let mut settings = ServerSettings::default();
    settings.port = 0;
    assert!(validate_settings(&settings).is_err());
    settings.port = 25565;
    settings.motd = "hello\nserver-port=1".into();
    assert!(validate_settings(&settings).is_err());
    for command in ["stop\nsay injected", "stop\r", "\0stop", ""] {
        assert!(validate_console_command(command).is_err());
    }
    assert_eq!(
        validate_console_command(" /whitelist add Aurora ").unwrap(),
        "whitelist add Aurora"
    );
    let safe=redact_console("Authorization: Bearer private-bearer-token accessToken=private-access password=private-password");
    for secret in ["private-bearer-token", "private-access", "private-password"] {
        assert!(!safe.contains(secret));
    }
}
#[test]
fn console_masks_login_passwords_in_memory_and_on_disk() {
    let dir = fixture_directory();
    let registry = ServerRegistry::default();
    for command in [
        "login", "L", "register", "reg", "changePassword", "changepw",
        "authme register Aurora", "AuthMe PASSWORD Aurora", "authme changepassword Aurora",
    ] {
        let submitted = format!("{command} fixture-first fixture-second");
        let validated = validate_console_command(&format!("/{submitted}")).unwrap();
        assert!(validated == submitted);
        registry.log("server", &dir, "command", &format!("> {validated}"), &None);
        let message = registry.logs.lock().unwrap()["server"].back().unwrap().message.clone();
        assert!(message == format!("> {command} [已隐藏]"), "{command}");
        assert!(redact_console(&message) == message);
    }
    let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap();
    cleanup(&dir);
    assert!(!saved.contains("fixture-"));
    assert_eq!(redact_console("> whitelist add Aurora"), "> whitelist add Aurora");
    assert_eq!(redact_console("> say login complete"), "> say login complete");
}
#[test]
fn console_redacts_entire_authorization_values_for_any_scheme() {
    for header in ["Authorization", "pRoXy-AuThOriZation"] {
        for value in [
            "Basic fixture==", "Bearer fixture", "Negotiate fixture==",
            "Digest username=\"Aurora\", realm=\"local\", response=\"fixture\"",
            "Custom fixture extra",
        ] {
            let line = format!("INFO {header}: {value}");
            assert_eq!(redact_console(&line), format!("INFO {header}: [已隐藏]"));
        }
    }
}
#[test]
fn server_definition_cannot_point_at_another_server_directory() {
    let dir = fixture_directory();
    let value = definition();
    save_definition(&dir, &value).unwrap();
    assert!(load_definition(&dir).unwrap_err().contains("标识"));
    cleanup(&dir);
}
#[test]
fn lumen_server_preparation_cannot_spawn_after_cancellation_or_permission_change() {
    use crate::downloads::{AdmissionCheck, DownloadControl, TurnReservations, RESERVATION_OWNER};
    run(async {
        for cancel in [true, false] {
            let control = DownloadControl::default();
            let turn = Arc::new(TurnReservations::default());
            let allowed = Arc::new(AtomicBool::new(true));
            let owner = turn.clone();
            let permission = allowed.clone();
            let check: AdmissionCheck = Arc::new(move || permission.load(Ordering::Acquire));
            let track = move |control: &DownloadControl, id: &str| owner.track(control, id, None);
            RESERVATION_OWNER.scope((check, None, Box::new(track)), async {
                let task = control.begin_with_display("server-start", "1.21.4", "fixture", "server").unwrap();
                assert!(control.checkpoint().await.is_ok());
                if cancel {
                    turn.cancel();
                } else {
                    allowed.store(false, Ordering::Release);
                }
                let checkpoint = control.checkpoint().await;
                let mut spawned = false;
                let result = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
                    spawned = true;
                    Err("unexpected spawn".into())
                }).await;
                assert!(!spawned);
                assert_eq!(checkpoint.is_err(), cancel);
                assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
                assert!(control.is_idle());
                assert_eq!(control.list()[0].status, "cancelled");
            }).await;
        }
    });
}

#[test]
fn server_start_rechecks_lumen_after_claiming_the_process_boundary() {
    use crate::downloads::{AdmissionCheck, DownloadControl, TurnReservations, RESERVATION_OWNER};
    run(async {
        let control = DownloadControl::default();
        let turn = TurnReservations::default();
        let allowed = Arc::new(AtomicBool::new(true));
        let permission = allowed.clone();
        let check: AdmissionCheck = Arc::new(move || permission.load(Ordering::Acquire));
        let track = move |control: &DownloadControl, id: &str| turn.track(control, id, None);
        RESERVATION_OWNER.scope((check, None, Box::new(track)), async {
            let task = control.begin_with_display("server-start", "1.21.4", "fixture", "server").unwrap();
            let dir = fixture_directory();
            let registry = Arc::new(ServerRegistry::default());
            let command = Command::new(dir.join("no-executable"));
            let result = finish_server_start(&control, &task, Ok(command), |command| {
                allowed.store(false, Ordering::Release);
                registry.spawn_owned(
                    "fixture".into(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565),
                    command, None, || control.check_spawn(&task),
                )
            }).await;
            cleanup(&dir);
            assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
            assert_eq!(control.list()[0].status, "cancelled");
            assert!(!registry.any_running());
        }).await;
    });
}

#[test]
fn server_start_honors_pause_cancel_and_reports_real_spawn_errors() {
    run(async {
        let control = crate::downloads::DownloadControl::default();
        let begin = || control.begin("server-start", "1.21.4", "fixture").unwrap();
        let job = |id: &str| control.list().into_iter().find(|job| job.id == id).unwrap();
        let task = begin();
        control.set_paused(&task, true);
        let pending = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
            panic!("cancelled task reached spawn")
        });
        tokio::pin!(pending);
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut pending).await.is_err());
        assert_eq!(job(&task).status, "paused");
        control.cancel(&task);
        assert_eq!(pending.await.err().unwrap(), crate::downloads::CANCELLED);
        assert_eq!(job(&task).status, "cancelled");

        let task = begin();
        let result = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
            assert_eq!(job(&task).status, "running");
            Err("spawn failed".into())
        }).await;
        assert_eq!(result.err().as_deref(), Some("spawn failed"));
        assert_eq!(job(&task).status, "failed");
        assert_eq!(job(&task).error.as_deref(), Some("spawn failed"));

        let task = begin();
        let result = finish_server_start(&control, &task, Err("preparation failed".into()), |_| {
            panic!("failed preparation reached spawn")
        }).await;
        assert!(result.is_err());
        assert_eq!(job(&task).status, "failed");
    });
}

#[test]
fn stopping_unknown_processes_is_rejected() {
    run(async {
        let registry = ServerRegistry::default();
        assert!(registry
            .stop("arbitrary-process", true, &None, None)
            .await
            .is_err());
        assert!(registry
            .write_command("arbitrary-process", "stop", None)
            .await
            .is_err());
    });
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq)]
enum PreviousRecord {
    Matching,
    Stale,
    Copied,
    Legacy,
}

#[cfg(windows)]
async fn previous_server_fixture(force: bool, kind: PreviousRecord) {
    use tokio::io::AsyncBufReadExt;
    use PreviousRecord::*;

    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.join("données"), Default::default(), crate::storage::test_client());
    let registry = ServerRegistry::default();
    let definition = definition();
    let id = &definition.id;
    let dir = server_directory(&state, id).unwrap();
    fs::create_dir_all(&dir).unwrap();
    save_definition(&dir, &definition).unwrap();
    let original = if kind == Copied { root.join("original/servers").join(id) } else { dir.clone() };
    fs::create_dir_all(&original).unwrap();
    let records = server_records(&state).unwrap();
    fs::create_dir_all(&records).unwrap();
    let path = records.join(format!("{id}.json"));
    let script = r#"
            $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
            $listener.Start()
            $worker = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 180' -WindowStyle Hidden -PassThru
            [Console]::WriteLine("$($listener.LocalEndpoint.Port) $($worker.Id) $($worker.StartTime.ToFileTimeUtc())")
            [void][Console]::ReadLine()
            $worker.Kill()
            $worker.WaitForExit()
        "#;
    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .current_dir(&original)
        .creation_flags(0x08000000)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
        .kill_on_drop(true).spawn().unwrap();
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    tokio::time::timeout(FIXTURE_TIMEOUT, stdout.read_line(&mut ready)).await.unwrap().unwrap();
    let mut values = ready.split_whitespace();
    let port = values.next().unwrap().parse().unwrap();
    let worker = Identity {
        pid: values.next().unwrap().parse().unwrap(),
        created: values.next().unwrap().parse().unwrap(),
    };
    let worker = process::open_alive(worker).unwrap();
    let pid = child.id().unwrap();
    let mut record = serde_json::json!({
        "serverId": id, "pid": pid, "created": child_created(&child).unwrap() + u64::from(kind == Stale),
        "bindAddress": "127.0.0.1", "port": port,
    });
    if kind != Legacy {
        record["directory"] = original.canonicalize().unwrap().to_string_lossy().to_uppercase().into();
    }
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let binding = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let info = server_info(&state, &registry, definition.clone()).unwrap();
    let in_use = registry.binding_in_use(&state, binding).unwrap();
    let result = stop_managed_server_for_state(None, &state, &registry, id, force, None).await;
    let stopped = child.try_wait().unwrap().is_some();
    let worker_stopped = process::wait_held(&worker, Duration::from_millis(250));
    if !stopped {
        drop(child.stdin.take());
        tokio::time::timeout(FIXTURE_TIMEOUT, child.wait()).await.unwrap().unwrap();
    }
    assert!(registry.try_hold().is_some());
    assert_eq!(stopped, force && kind == Matching);
    assert_eq!(worker_stopped, force && kind == Matching);
    assert_eq!(info.pid, matches!(kind, Matching | Legacy).then_some(pid));
    assert_eq!(in_use, matches!(kind, Matching | Legacy));
    if kind == Copied {
        assert!(result.is_err());
        assert_eq!(info.status, "stopped");
    } else if kind == Legacy {
        assert_eq!(result.unwrap_err(), PROCESS_UNVERIFIED);
        assert!(path.exists());
    } else if kind == Stale {
        assert!(!path.exists());
        assert_eq!(expected(result.unwrap_err()).code, "server.processUnavailable");
    } else if !force {
        assert!(path.exists());
        assert_eq!(expected(result.unwrap_err()).code, "server.forceStopOnly");
    } else {
        result.unwrap();
        assert!(!path.exists());
        assert!(!registry.binding_in_use(&state, binding).unwrap());
        assert!(std::net::TcpListener::bind(binding).is_ok());
        assert!(check_previous_server(&state, id).is_ok());
        assert!(registry.require_stopped(id).is_ok());
        let info = server_info(&state, &registry, definition).unwrap();
        assert!(info.pid.is_none());
        assert_eq!(info.status, "stopped");
    }
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn previous_server_force_stop_ends_tree_and_releases_port_lock_and_record() {
    run(previous_server_fixture(true, PreviousRecord::Matching));
}

#[cfg(windows)]
#[test]
fn a_copied_server_record_is_hidden_and_cannot_stop_the_original() {
    run(previous_server_fixture(true, PreviousRecord::Copied));
}

#[cfg(windows)]
#[test]
fn a_legacy_server_record_is_visible_but_cannot_authorize_force_stop() {
    run(previous_server_fixture(true, PreviousRecord::Legacy));
}

#[cfg(windows)]
#[test]
fn previous_server_mismatched_creation_time_clears_record_without_stopping_anything() {
    run(previous_server_fixture(true, PreviousRecord::Stale));
}

#[cfg(windows)]
#[test]
fn previous_server_graceful_stop_requires_force_and_preserves_record() {
    run(previous_server_fixture(false, PreviousRecord::Matching));
}

#[cfg(windows)]
#[test]
fn surviving_server_blocks_update_and_reset_without_becoming_an_owned_child() {
    let root = fixture_directory();
    let state = Arc::new(LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client()));
    let id = definition().id;
    let dir = server_directory(&state, &id).unwrap();
    let records = server_records(&state).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&records).unwrap();
    let identity = process::current().unwrap();
    let mut record = ServerRecord {
        server_id: id.clone(), directory: Some(dir.canonicalize().unwrap()),
        pid: identity.pid, created: identity.created, bind_address: "127.0.0.1".parse().unwrap(), port: 25570,
    };
    let path = records.join(format!("{id}.json"));
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let registry = ServerRegistry::default();
    let updates = crate::updates::UpdateService::default();
    let busy = || crate::updates::activity(&state, &updates, &registry).unwrap().servers;
    assert!(!registry.any_running());
    assert!(busy());
    let auth = crate::auth::AuthService::new(state.data_dir.clone(), &state.snapshot().unwrap().config);
    let mcp = crate::assistant::McpService::default();
    let reset = run(crate::launcher_reset::reset_launcher_state_inner(&state, &auth, &registry, &mcp, &updates));
    assert_eq!(reset.err().as_deref(), Some(crate::errors::RESET_SERVER_RUNNING));
    record.created += 1;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(!busy());
    fs::remove_dir(dir).unwrap();
    assert!(!busy(), "a stale process stays stale when its folder disappears");
    record.created = identity.created;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(busy(), "a live process with an unverifiable folder must block installation");
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn server_records_refuse_only_verified_processes_and_discard_stale_data() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let definition = definition();
    let id = &definition.id;
    let records = server_records(&state).unwrap();
    fs::create_dir_all(&records).unwrap();
    let path = records.join(format!("{id}.json"));
    let identity = process::current().unwrap();
    let mut record = ServerRecord {
        server_id: id.clone(), directory: None, pid: identity.pid, created: identity.created,
        bind_address: "127.0.0.1".parse().unwrap(), port: 25570,
    };
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(check_previous_server(&state, &id.to_ascii_uppercase()).is_err());
    let error = expected(check_previous_server(&state, id).unwrap_err());
    assert_eq!(error.code, "server.stillRunning");
    assert_eq!(error.params["pid"], identity.pid);
    let registry = ServerRegistry::default();
    let info = server_info(&state, &registry, definition.clone()).unwrap();
    assert_eq!(info.pid, Some(identity.pid));
    assert_eq!(info.status, "error");
    assert!(info.error.unwrap().contains(&identity.pid.to_string()));
    assert!(!registry.any_running());
    assert!(registry.binding_in_use(&state, "0.0.0.0:25570".parse().unwrap()).unwrap());
    assert!(!registry.binding_in_use(&state, "127.0.0.2:25570".parse().unwrap()).unwrap());
    record.created += 1;
    for bytes in [serde_json::to_vec(&record).unwrap(), b"{".to_vec(), vec![0; 4097]] {
        fs::write(&path, bytes).unwrap();
        check_previous_server(&state, id).unwrap();
        assert!(!path.exists());
    }
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aurora_review_stop_failure_keeps_the_window_and_permits_another_close() {
    run(async {
        let registry = ServerRegistry::default();
        registry.fixture_alive("Aurora");
        assert!(registry.request_exit(|| {}));
        assert!(!registry.shutdown(Duration::from_millis(50)).await);
        assert!(registry.any_running());
        assert!(registry.reserve_exit(), "failed stop must allow retry");
    });
}

#[test]
fn aurora_cannot_close_mid_spawn_or_spawn_after_close_is_reserved() {
    let registry = ServerRegistry::default();
    let spawn = registry.exit.lock().unwrap();
    assert!(!registry.reserve_exit());
    drop(spawn);
    assert!(registry.reserve_exit());
    assert!(!registry.reserve_exit());
    registry.cancel_exit();
    assert!(registry.reserve_exit());
    assert!(!registry.request_exit(|| panic!("no servers")));
    registry.cancel_exit();
    assert!(!registry.reserve_exit());
}

#[cfg(windows)]
#[test]
fn exit_stops_servers_once_and_forces_only_the_one_that_does_not_exit() {
    run(async {
        let registry = Arc::new(ServerRegistry::default());
        let dir = fixture_directory();
        let mut ids = Vec::new();
        for action in ["exit 0", "Start-Sleep -Seconds 60"] {
            let id = uuid::Uuid::new_v4().to_string();
            let mut command = Command::new("powershell.exe");
            command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
                &format!("[Console]::WriteLine('READY'); if ([Console]::ReadLine() -eq 'stop') {{ [Console]::WriteLine('SAVED'); {action} }}")]);
            registry.spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25570), command, None, || Ok(())).unwrap();
            let record: ServerRecord = serde_json::from_slice(&fs::read(dir.join(format!("{id}.json"))).unwrap()).unwrap();
            assert_eq!(record.pid, registry.process(&id).unwrap().unwrap().pid);
            assert_eq!(record.port, 25570);
            assert_eq!(record.directory, Some(dir.canonicalize().unwrap()));
            ids.push(id);
        }
        let logged = |id: &str, text: &str| registry.logs.lock().unwrap()
            .get(id).is_some_and(|rows| rows.iter().any(|row| row.message.contains(text)));
        wait_for(|| ids.iter().all(|id| logged(id, "READY"))).await;
        let mut prevented = 0;
        assert!(registry.request_exit(|| prevented += 1));
        assert!(!registry.request_exit(|| prevented += 1));
        assert_eq!(prevented, 2);
        // Long enough for PowerShell to exit by itself on a busy computer, and far from its 60 s sleep.
        let budget = FORCE_STOP_RESERVE + Duration::from_secs(6);
        let started = std::time::Instant::now();
        assert!(registry.shutdown(budget).await);
        assert!(started.elapsed() < budget * 2);
        assert!(!registry.any_running());
        assert!(!registry.request_exit(|| panic!("final exit must proceed")));
        assert!(ids.iter().all(|id| logged(id, "服务端已退出")));
        for id in &ids {
            assert!(logged(id, "SAVED"));
            assert!(!dir.join(format!("{id}.json")).exists());
        }
        let code = |id: &str| *registry.process(id).unwrap().unwrap().exit_code.lock().unwrap();
        assert_eq!(code(&ids[0]), Some(0));
        assert_ne!(code(&ids[1]), Some(0));
        cleanup(&dir);
    });
}

#[test]
fn replaced_session_output_is_dropped_without_marking_a_replacement_ready() {
    run(async {
        let dir = fixture_directory();
        let registry = ServerRegistry::default();
        let id = "fixture";
        registry.fixture_alive(id);
        let previous = registry.process(id).unwrap().unwrap();
        previous.alive.store(false, Ordering::SeqCst);
        registry.fixture_alive(id);
        let current = registry.process(id).unwrap().unwrap();
        *current.status.lock().unwrap() = "starting".into();
        let line = "Done (fixture)! For help";
        registry.pump(line.as_bytes(), previous, id.into(), dir.clone(), "stderr", None).await;
        assert!(
            !registry.logs.lock().unwrap().get(id).is_some_and(|rows| rows.iter().any(|row| row.message == line)),
            "output from an old session reached the replacement session"
        );
        let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap_or_default();
        assert!(!saved.contains(line), "old output reached the new console file");
        assert_eq!(*current.status.lock().unwrap(), "starting");
        registry.pump(line.as_bytes(), current.clone(), id.into(), dir.clone(), "stdout", None).await;
        assert_eq!(*current.status.lock().unwrap(), "running");
        assert_eq!(registry.logs.lock().unwrap()[id].back().unwrap().message, line);
        cleanup(&dir);
    });
}

#[test]
fn redacted_console_lines_keep_truncation_on_both_log_read_paths() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let value = definition();
    let id = &value.id;
    let dir = server_directory(&state, id).unwrap();
    fs::create_dir_all(&dir).unwrap();
    save_definition(&dir, &value).unwrap();
    let registry = ServerRegistry::default();
    registry.fixture_alive(id);
    let entry = registry.process(id).unwrap().unwrap();
    let line = format!("Authorization: Bearer {}", "private".repeat(3000));
    let input = format!("{line}\n{line}");
    run(registry.pump(input.as_bytes(), entry, id.clone(), dir, "stdout", None));
    for reader in [&registry, &ServerRegistry::default()] {
        let logs = read_managed_server_logs_for_state(&state, reader, id, None).unwrap();
        assert_eq!(logs.len(), 2);
        for log in logs {
            assert_eq!(log.message, format!("Authorization: [已隐藏]{LINE_TRUNCATED}"));
        }
    }
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_console_lines_keep_their_truncation_marker() {
    run(async {
        let dir = fixture_directory();
        let registry = ServerRegistry::default();
        let id = "fixture";
        registry.fixture_alive(id);
        let entry = registry.process(id).unwrap().unwrap();
        let long = "a".repeat(20 * 1024);
        // With a newline, and as a final line the server never ended.
        for input in [format!("{long}\n"), long.clone()] {
            registry.pump(input.as_bytes(), entry.clone(), id.into(), dir.clone(), "stdout", None).await;
            let message = registry.logs.lock().unwrap()[id].back().unwrap().message.clone();
            assert!(message.ends_with("…[日志行已截断]"), "{} chars, no marker", message.chars().count());
            assert!(message.chars().count() <= 8192);
            assert_eq!(redact_console(&message), message);
        }
        let short = format!("{}\n", "b".repeat(100));
        registry.pump(short.as_bytes(), entry, id.into(), dir.clone(), "stdout", None).await;
        assert_eq!(registry.logs.lock().unwrap()[id].back().unwrap().message, "b".repeat(100));
        cleanup(&dir);
    });
}

#[cfg(windows)]
#[test]
fn previous_session_blocks_update_and_eula_without_rewriting_files() {
    run(async {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.join("data"), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let value = definition();
        let id = value.id.clone();
        let dir = server_directory(&state, &id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        save_definition(&dir, &value).unwrap();
        atomic_write(&dir, "server.properties", update_properties("", &value.settings).as_bytes()).unwrap();
        atomic_write(&dir, "eula.txt", b"eula=false\n").unwrap();
        let records = server_records(&state).unwrap();
        fs::create_dir_all(&records).unwrap();
        let identity = process::current().unwrap();
        let record = ServerRecord {
            server_id: id.clone(),
            directory: Some(dir.canonicalize().unwrap()),
            pid: identity.pid,
            created: identity.created,
            bind_address: "127.0.0.1".parse().unwrap(),
            port: 25565,
        };
        fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&record).unwrap()).unwrap();
        let properties_before = fs::read(dir.join("server.properties")).unwrap();
        let definition_before = fs::read(dir.join("server.json")).unwrap();
        let eula_before = fs::read(dir.join("eula.txt")).unwrap();
        let mut changed = value.settings.clone();
        changed.port = 25570;
        changed.motd = "rewritten under a running server".into();
        let update_result = update_managed_server_inner(&state, &registry, id.clone(), changed, None).await;
        let eula_result = set_managed_server_eula_inner(&state, &registry, id.clone(), true).await;
        assert_eq!(
            fs::read(dir.join("server.properties")).unwrap(),
            properties_before,
            "update rewrote server.properties under a server from the previous session"
        );
        assert_eq!(
            fs::read(dir.join("server.json")).unwrap(),
            definition_before,
            "update changed server.json under a server from the previous session"
        );
        assert_eq!(
            fs::read(dir.join("eula.txt")).unwrap(),
            eula_before,
            "eula acceptance was rewritten under a server from the previous session"
        );
        let expected_error = format!("{SERVER_STILL_RUNNING}{}", identity.pid);
        assert_eq!(update_result.err().expect("update must refuse"), expected_error);
        assert_eq!(eula_result.err().expect("eula change must refuse"), expected_error);
        assert_eq!(expected(expected_error).code, "server.stillRunning");
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[cfg(windows)]
#[test]
fn unverifiable_previous_server_blocks_update_and_eula_fail_closed() {
    run(async {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.join("data"), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let value = definition();
        let id = value.id.clone();
        let records = server_records(&state).unwrap();
        fs::create_dir_all(&records).unwrap();
        let identity = process::current().unwrap();
        let record = ServerRecord {
            server_id: id.clone(),
            directory: Some(root.join("missing-server-directory")),
            pid: identity.pid,
            created: identity.created,
            bind_address: "127.0.0.1".parse().unwrap(),
            port: 25565,
        };
        fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&record).unwrap()).unwrap();
        let start_error = check_previous_server(&state, &id).unwrap_err();
        assert_eq!(start_error, PROCESS_UNVERIFIED);
        let update_error = update_managed_server_inner(&state, &registry, id.clone(), ServerSettings::default(), None)
            .await
            .err()
            .expect("update must fail closed");
        let eula_error = set_managed_server_eula_inner(&state, &registry, id.clone(), true)
            .await
            .err()
            .expect("eula change must fail closed");
        assert_eq!(update_error, start_error);
        assert_eq!(eula_error, start_error);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn final_status_is_not_replaced_by_stopping() {
    run(async {
        let registry = ServerRegistry::default();
        for status in ["stopped", "error"] {
            let id = format!("fixture-{status}");
            let (kill, _requests) = mpsc::channel(1);
            let entry = Arc::new(OwnedServer {
                pid: 1,
                binding: server_binding(&ServerSettings::default(), 25565),
                record: None,
                alive: AtomicBool::new(true),
                stdin: tokio::sync::Mutex::new(None),
                kill,
                status: Mutex::new(status.into()),
                exit_code: Mutex::new(None),
            });
            registry.processes.lock().unwrap().insert(id.clone(), entry.clone());
            registry.stop(&id, true, &None, None).await.unwrap();
            assert_eq!(*entry.status.lock().unwrap(), status);
        }
    });
}

#[test]
fn monitor_retries_transient_exit_query_errors_before_finishing() {
    run(async {
        let error = || std::io::Error::new(std::io::ErrorKind::Other, "fixture query error");
        let mut script = std::collections::VecDeque::from([
            ExitQuery::Error(error()),
            ExitQuery::Error(error()),
            ExitQuery::Running,
            ExitQuery::Exited(ChildExit { code: Some(0), success: true }),
        ]);
        let mut calls = 0u32;
        let (_tx, mut rx) = mpsc::channel(1);
        let outcome = wait_for_child_exit(
            &mut (),
            &mut rx,
            |_| {
                calls += 1;
                script.pop_front().unwrap_or(ExitQuery::Running)
            },
            |_| Ok(()),
            |_, _| {},
        )
        .await;
        assert!(matches!(outcome, ExitOutcome::Exited(exit) if exit == ChildExit { code: Some(0), success: true }));
        assert_eq!(calls, 4, "a transient query error must be retried, not treated as an exit");
    });
}

#[test]
fn aurora_waits_for_confirmed_termination_after_repeated_query_errors() {
    run(async {
        let (_tx, mut rx) = mpsc::channel(1);
        let mut calls = 0;
        let mut reported = false;
        let outcome = wait_for_confirmed_exit(
            &mut (),
            &mut rx,
            |_| {
                calls += 1;
                if calls <= EXIT_QUERY_RETRIES {
                    ExitQuery::Error(std::io::Error::other("Aurora"))
                } else {
                    ExitQuery::Exited(ChildExit { code: Some(0), success: true })
                }
            },
            |_| Ok(()),
            |_, _| {},
            |_| reported = true,
        ).await;
        assert!(reported);
        assert!(matches!(outcome, ExitOutcome::Exited(_)));
    });
}

#[test]
fn monitor_gives_up_after_repeated_exit_query_errors() {
    run(async {
        let error = || std::io::Error::new(std::io::ErrorKind::Other, "fixture query error");
        let mut script = std::collections::VecDeque::from(
            (0..EXIT_QUERY_RETRIES + 2).map(|_| ExitQuery::Error(error())).collect::<Vec<_>>(),
        );
        let mut calls = 0u32;
        let (_tx, mut rx) = mpsc::channel(1);
        let outcome = wait_for_child_exit(
            &mut (),
            &mut rx,
            |_| {
                calls += 1;
                script.pop_front().unwrap_or(ExitQuery::Running)
            },
            |_| Ok(()),
            |_, _| {},
        )
        .await;
        assert!(matches!(outcome, ExitOutcome::QueryFailed(_)));
        assert_eq!(calls, EXIT_QUERY_RETRIES, "only repeated query errors end monitoring");
    });
}

#[test]
fn query_failed_exit_reports_error_and_keeps_the_process_record() {
    let dir = fixture_directory();
    let record = dir.join("server.json");
    fs::write(&record, b"{}").unwrap();
    #[cfg(windows)]
    let marker = crate::processes::spawn_reservation::reserve(&dir, "server").unwrap();
    let owned = MonitoredRecord {
        path: record.clone(),
        bytes: b"{}".to_vec(),
        pending: crate::launch_files::file_stamp(&record.with_extension("pending"), 1024),
    };
    let report = finish_monitored_exit(
        &ExitOutcome::QueryFailed(std::io::Error::other("fixture query failure")),
        Some(&owned),
    );
    assert_eq!(report.status, "error");
    assert_eq!(report.exit_code, None);
    assert!(report.message.contains("fixture query failure"));
    assert!(record.exists(), "a failed exit query lost the process record");
    #[cfg(windows)]
    assert!(marker.exists(), "a failed exit query lost the reservation");

    let exited = finish_monitored_exit(
        &ExitOutcome::Exited(ChildExit { code: Some(0), success: true }),
        Some(&owned),
    );
    assert_eq!(exited.status, "stopped");
    assert_eq!(exited.exit_code, Some(0));
    assert!(!record.exists(), "a confirmed exit kept the process record");
    #[cfg(windows)]
    assert!(!marker.exists(), "a confirmed exit kept the reservation");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn stop_signal_ends_a_child_through_wait_for_child_exit() {
    run(async {
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 60",
        ]);
        let mut child = command.spawn().unwrap();
        let (stop_tx, mut receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = stop_tx.send(()).await;
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(8),
            wait_for_child_exit(
                &mut child,
                &mut receiver,
                query_child_exit,
                |child| child.start_kill().map_err(|error| error.to_string()),
                |_, _| {},
            ),
        )
        .await
        .expect("the stop signal did not end the child");
        assert!(
            matches!(outcome, ExitOutcome::Exited(_)),
            "the stopped child did not confirm its exit"
        );
    });
}

#[cfg(windows)]
#[test]
fn old_monitor_finishing_after_replacement_writes_nothing_to_new_session() {
    run(async {
        let dir = fixture_directory();
        let id = uuid::Uuid::new_v4().to_string();
        let registry = Arc::new(ServerRegistry::default());
        let (kill, _requests) = mpsc::channel(1);
        let record = dir.join("Aurora.json");
        fs::write(&record, b"record").unwrap();
        let old = Arc::new(OwnedServer {
            pid: 1,
            binding: server_binding(&ServerSettings::default(), 25565),
            record: Some(MonitoredRecord { path: record.clone(), bytes: b"record".to_vec(), pending: None }),
            alive: AtomicBool::new(true),
            stdin: tokio::sync::Mutex::new(None),
            kill,
            status: Mutex::new("running".into()),
            exit_code: Mutex::new(None),
        });
        registry.processes.lock().unwrap().insert(id.clone(), old.clone());
        let held_stdin = old.stdin.lock().await;
        // A helper still owns the write end, so this reader cannot see EOF.
        let (mut pipe, _helper) = tokio::io::duplex(64);
        let reader = tokio::spawn(async move {
            let _ = pipe.read_u8().await;
        });
        let reader_status = reader.abort_handle();
        let mut command = Command::new("powershell.exe");
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "exit 0"]);
        let child = command.spawn().unwrap();
        let (_kill, receiver) = mpsc::channel(1);
        let monitor = tokio::spawn({
            let registry = registry.clone();
            let old = old.clone();
            let id = id.clone();
            let dir = dir.clone();
            async move {
                registry.monitor(child, receiver, old, id, dir, None, vec![reader]).await;
            }
        });
        tokio::time::timeout(FIXTURE_TIMEOUT, async {
            while record.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the old monitor did not observe the child exit");
        assert!(reader_status.is_finished(), "a helper kept the old reader alive");
        let (kill, _requests) = mpsc::channel(1);
        let replacement = Arc::new(OwnedServer {
            pid: 2,
            binding: server_binding(&ServerSettings::default(), 25565),
            record: None,
            alive: AtomicBool::new(true),
            stdin: tokio::sync::Mutex::new(None),
            kill,
            status: Mutex::new("starting".into()),
            exit_code: Mutex::new(None),
        });
        registry.processes.lock().unwrap().insert(id.clone(), replacement.clone());
        drop(held_stdin);
        tokio::time::timeout(FIXTURE_TIMEOUT, monitor)
            .await
            .expect("the old monitor did not finish")
            .unwrap();
        let in_ring = registry.logs.lock().unwrap().get(&id).is_some_and(|rows| {
            rows.iter().any(|row| row.message.contains("服务端已退出"))
        });
        assert!(!in_ring, "the old monitor wrote its exit line into the replacement session ring");
        let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap_or_default();
        assert!(
            !saved.contains("服务端已退出"),
            "the old monitor wrote its exit line into the replacement session console log"
        );
        assert_eq!(*replacement.status.lock().unwrap(), "starting");
        cleanup(&dir);
    });
}

struct FakeSpawnCleanup {
    kill: Option<std::io::Error>,
    queries: std::collections::VecDeque<std::io::Result<Option<()>>>,
}

impl SpawnCleanupTarget for FakeSpawnCleanup {
    fn start_kill(&mut self) -> std::io::Result<()> {
        match self.kill.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
    fn try_wait(&mut self) -> std::io::Result<Option<()>> {
        self.queries.pop_front().unwrap_or(Ok(None))
    }
}

#[test]
fn unconfirmed_failed_spawn_child_keeps_its_record() {
    let dir = fixture_directory();
    let record = dir.join("server.json");
    let timeout = Duration::from_millis(20);

    fs::write(&record, b"{}").unwrap();
    let mut kill_failed = FakeSpawnCleanup {
        kill: Some(std::io::Error::other("fixture kill failure")),
        queries: Default::default(),
    };
    let result = cleanup_spawned_child(&mut kill_failed, Some(&record), timeout);
    assert!(record.exists(), "a child whose kill failed lost its process record");
    assert!(
        result.is_err(),
        "a failed kill must report a cleanup failure"
    );

    fs::write(&record, b"{}").unwrap();
    let mut query_failed = FakeSpawnCleanup {
        kill: None,
        queries: std::collections::VecDeque::from([Err(std::io::Error::other("fixture query failure"))]),
    };
    let result = cleanup_spawned_child(&mut query_failed, Some(&record), timeout);
    assert!(record.exists(), "a child whose exit query failed lost its process record");
    assert!(
        result.is_err(),
        "a failed exit query must report a cleanup failure"
    );

    fs::write(&record, b"{}").unwrap();
    let mut never_exits = FakeSpawnCleanup { kill: None, queries: Default::default() };
    let result = cleanup_spawned_child(&mut never_exits, Some(&record), timeout);
    assert!(record.exists(), "a child that timed out on exit lost its process record");
    assert!(
        result.is_err(),
        "a timed out exit wait must report a cleanup failure"
    );

    let mut exited = FakeSpawnCleanup {
        kill: None,
        queries: std::collections::VecDeque::from([Ok(None), Ok(Some(()))]),
    };
    cleanup_spawned_child(&mut exited, Some(&record), timeout).unwrap();
    assert!(!record.exists(), "a confirmed exited child kept its process record");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn failed_spawn_after_process_creation_removes_its_record_and_stops_the_child() {
    let dir = fixture_directory();
    let records = dir.join("records");
    let registry = Arc::new(ServerRegistry::default());
    let poison = registry.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poison.processes.lock().unwrap();
        panic!("fixture process table lock poison");
    })
    .join();
    let id = uuid::Uuid::new_v4().to_string();
    let marker = format!("voxelight-spawn-cleanup-{}", uuid::Uuid::new_v4());
    let mut command = Command::new("powershell.exe");
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &format!("Start-Sleep -Seconds 30; # {marker}"),
    ]);
    let result = registry.spawn_owned(
        id.clone(),
        dir.clone(),
        &records,
        server_binding(&ServerSettings::default(), 25565),
        command,
        None,
        || Ok(()),
    );
    assert_eq!(result.err().as_deref(), Some("服务端进程锁异常"));
    let record = records.join(format!("{id}.json"));
    assert!(!record.exists(), "a failed spawn left its process record behind");
    let query = format!(
        "@(Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{marker}*' }}).Count"
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &query])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "0", "the failed spawn left its child running");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn server_command_errors_serialize_specific_codes() {
    // Infer the actual error type of each Tauri command without a running window.
    fn wire<A, T, E, F>(_: impl FnOnce(A) -> F, detail: &str) -> Value
    where
        F: std::future::Future<Output = Result<T, E>>,
        E: From<String> + Serialize,
    {
        serde_json::to_value(E::from(detail.to_owned())).unwrap()
    }
    let settings = wire(|(s, r, id, v)| update_managed_server(s, r, id, v, None, None), SETTINGS_NOT_RESTORED);
    let command = wire(|(a, s, r, id, c)| send_managed_server_command(a, s, r, id, c, None), CONSOLE_TIMEOUT);
    assert_eq!(settings["code"], "server.settingsNotRestored");
    assert_eq!(command["code"], "server.consoleTimeout");
}

#[test]
fn blocked_console_times_out_and_force_stop_bypasses_stdin() {
    run(async {
        let registry = ServerRegistry::default();
        let id = "fixture";
        registry.fixture_alive(id);
        let mut entry = registry.processes.lock().unwrap().remove(id).unwrap();
        let (kill, mut requests) = mpsc::channel(1);
        Arc::get_mut(&mut entry).unwrap().kill = kill;
        registry.processes.lock().unwrap().insert(id.into(), entry.clone());
        let _locked = entry.stdin.lock().await;
        let result = tokio::time::timeout(Duration::from_secs(7), registry.stop(id, false, &None, None)).await;
        assert!(result.unwrap().unwrap_err().contains("超时"));
        tokio::time::timeout(Duration::from_secs(1), registry.stop(id, true, &None, None)).await.unwrap().unwrap();
        assert_eq!(requests.try_recv(), Ok(()));
    });
}

#[cfg(windows)]
#[test]
fn owned_fixture_process_supports_console_and_graceful_stop_without_accepting_eula() {
    run(async {
        let dir = fixture_directory();
        let registry = Arc::new(ServerRegistry::default());
        let id = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new("powershell.exe");
        command.args(["-NoLogo","-NoProfile","-NonInteractive","-Command",r#"[Console]::WriteLine('Done (fixture)! For help'); while (($line = [Console]::ReadLine()) -ne $null) { if ($line -eq 'stop') { [Console]::WriteLine('SAVED_AND_STOPPED'); break }; [Console]::WriteLine('RECEIVED:' + $line) }"#]);
        registry
            .spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565), command, None, || Ok(()))
            .unwrap();
        wait_for(|| {
            registry
                .process(&id)
                .unwrap()
                .unwrap()
                .status
                .lock()
                .unwrap()
                .as_str()
                == "running"
        })
        .await;
        registry.write_command(&id, "list", None).await.unwrap();
        wait_for(|| {
            registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                logs.iter()
                    .any(|line| line.message.contains("RECEIVED:list"))
            })
        })
        .await;
        registry.stop(&id, false, &None, None).await.unwrap();
        wait_for(|| {
            !registry.running(&id)
                && registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                    logs.iter()
                        .any(|line| line.message.contains("SAVED_AND_STOPPED"))
                        && logs
                            .iter()
                            .any(|line| line.message.contains("服务端已退出"))
                })
        })
        .await;
        assert!(!dir.join("eula.txt").exists());
        assert_eq!(
            *registry
                .process(&id)
                .unwrap()
                .unwrap()
                .exit_code
                .lock()
                .unwrap(),
            Some(0)
        );
        cleanup(&dir);
    });
}
#[cfg(windows)]
#[test]
fn forced_stop_targets_only_the_fixture_child_owned_by_this_registry() {
    run(async {
        let dir = fixture_directory();
        let registry = Arc::new(ServerRegistry::default());
        let id = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::WriteLine('FIXTURE_READY'); Start-Sleep -Seconds 60",
        ]);
        registry
            .spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565), command, None, || Ok(()))
            .unwrap();
        wait_for(|| {
            registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                logs.iter()
                    .any(|line| line.message.contains("FIXTURE_READY"))
            })
        })
        .await;
        registry.stop(&id, true, &None, None).await.unwrap();
        wait_for(|| {
            !registry.running(&id)
                && registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                    logs.iter()
                        .any(|line| line.message.contains("服务端已退出"))
                })
        })
        .await;
        assert!(!dir.join("eula.txt").exists());
        assert!(registry.stop("not-owned", true, &None, None).await.is_err());
        cleanup(&dir);
    });
}

#[cfg(windows)]
fn spawn_with_locked_server_reservation(
    registry: &Arc<ServerRegistry>, state: &LauncherState, value: &ServerDefinition,
) -> PathBuf {
    use std::os::windows::fs::OpenOptionsExt;
    let records = server_records(state).unwrap();
    let marker = records.join(format!("{}.pending", value.id));
    let mut command = Command::new("powershell.exe");
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
        "if ([Console]::ReadLine() -ne 'stop') { exit 1 }"]);
    let mut lock = None;
    registry.spawn_owned(
        value.id.clone(), server_directory(state, &value.id).unwrap(), &records,
        server_binding(&value.settings, value.settings.port), command, None, || {
            // Allow reads and writes, but deny deletion through every startup retry.
            lock = Some(fs::OpenOptions::new().read(true).share_mode(3).open(&marker).unwrap());
            Ok(())
        },
    ).unwrap();
    drop(lock);
    assert!(marker.is_file() && marker.with_extension("json").is_file());
    marker
}

#[cfg(windows)]
#[test]
fn server_reservation_allows_restart_and_settings_after_confirmed_exit() {
    run(async {
        let (_, state, mut value) = settings_fixture();
        let registry = Arc::new(ServerRegistry::default());
        let marker = spawn_with_locked_server_reservation(&registry, &state, &value);
        registry.stop(&value.id, false, &None, None).await.unwrap();
        wait_for(|| !registry.running(&value.id)).await;
        assert_eq!(*registry.process(&value.id).unwrap().unwrap().exit_code.lock().unwrap(), Some(0));
        assert_eq!(check_previous_server(&state, &value.id), Ok(()));
        assert!(!marker.exists());
        value.settings.port = 25570;
        let saved = update_managed_server_inner(
            &state, &registry, value.id.clone(), value.settings.clone(), None,
        ).await.unwrap();
        assert_eq!(saved.settings.port, 25570);
        spawn_with_locked_server_reservation(&registry, &state, &value);
        registry.stop(&value.id, false, &None, None).await.unwrap();
        wait_for(|| !registry.running(&value.id)).await;
        assert!(!registry.any_running_with_records(&state));
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[cfg(windows)]
#[test]
fn server_reservation_keeps_a_replacement_even_from_the_same_launcher() {
    run(async {
        let (_, state, value) = settings_fixture();
        let registry = Arc::new(ServerRegistry::default());
        let marker = spawn_with_locked_server_reservation(&registry, &state, &value);
        fs::rename(&marker, marker.with_extension("old")).unwrap();
        crate::processes::spawn_reservation::reserve(&server_records(&state).unwrap(), &value.id).unwrap();
        registry.stop(&value.id, false, &None, None).await.unwrap();
        wait_for(|| !registry.running(&value.id)).await;
        assert_eq!(check_previous_server(&state, &value.id).unwrap_err(), PROCESS_UNVERIFIED);
        assert!(marker.is_file());
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[cfg(windows)]
#[test]
fn server_reservation_keeps_an_unverified_owner_after_exit() {
    run(async {
        let (_, state, value) = settings_fixture();
        let registry = Arc::new(ServerRegistry::default());
        let marker = spawn_with_locked_server_reservation(&registry, &state, &value);
        fs::write(&marker, b"{").unwrap();
        registry.stop(&value.id, false, &None, None).await.unwrap();
        wait_for(|| !registry.running(&value.id)).await;
        assert_eq!(check_previous_server(&state, &value.id).unwrap_err(), PROCESS_UNVERIFIED);
        assert_eq!(fs::read(&marker).unwrap(), b"{");
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[cfg(windows)]
#[test]
fn server_reservation_keeps_an_unverified_replacement_process_record() {
    run(async {
        let (_, state, value) = settings_fixture();
        let registry = Arc::new(ServerRegistry::default());
        let marker = spawn_with_locked_server_reservation(&registry, &state, &value);
        let path = marker.with_extension("json");
        let mut replacement: ServerRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        replacement.created = 0;
        let bytes = serde_json::to_vec(&replacement).unwrap();
        fs::write(&path, &bytes).unwrap();
        registry.stop(&value.id, false, &None, None).await.unwrap();
        wait_for(|| !registry.running(&value.id)).await;
        assert_eq!(check_previous_server(&state, &value.id).unwrap_err(), PROCESS_UNVERIFIED);
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(marker.is_file());
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[cfg(windows)]
#[test]
fn aurora_interrupted_spawn_blocks_server_restart_and_reset() {
    let (_, state, value) = settings_fixture();
    let records = server_records(&state).unwrap();
    fs::create_dir_all(&records).unwrap();
    let path = records.join(format!("{}.pending", value.id));
    fs::write(&path, serde_json::to_vec(&process::current().unwrap()).unwrap()).unwrap();
    assert!(check_previous_server(&state, &value.id).is_err());
    assert!(ServerRegistry::default().any_running_with_records(&state));
    assert!(path.exists());
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn aurora_shutdown_waits_for_a_busy_console_before_sending_stop() {
    run(async {
        let registry = Arc::new(ServerRegistry::default());
        let dir = fixture_directory();
        let id = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new("powershell.exe");
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
            "if ([Console]::ReadLine() -eq 'stop') { exit 0 } else { exit 1 }"]);
        registry.spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25570), command, None, || Ok(())).unwrap();
        let entry = registry.process(&id).unwrap().unwrap();
        let busy = entry.stdin.lock().await;
        let release = async {
            tokio::time::sleep(Duration::from_millis(5300)).await;
            drop(busy);
        };
        let (done, _) = futures_util::future::join(registry.shutdown(FORCE_STOP_RESERVE + Duration::from_secs(10)), release).await;
        assert!(done);
        assert_eq!(*entry.exit_code.lock().unwrap(), Some(0));
        cleanup(&dir);
    });
}

#[test]
fn aurora_verification_read_error_cancels_the_settings_intent() {
    let (dir, state, mut value) = settings_fixture();
    let file = dir.join("server.json");
    let moved = file.clone();
    crate::test_points::hook(&dir, "settings-intent", move || {
        fs::rename(&moved, moved.with_extension("held")).unwrap();
    });
    value.settings.port = 25570;
    value.settings.max_memory_mb = 4096;
    assert!(save_settings(&dir, &value.settings, None).is_err());
    fs::rename(file.with_extension("held"), &file).unwrap();
    let servers = list_managed_servers_inner(&state, &ServerRegistry::default()).unwrap();
    let saved = &servers[0].settings;
    assert_eq!((saved.port, saved.max_memory_mb), (25565, 2048));
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aurora_console_warns_once_per_failed_write_period() {
    let dir = fixture_directory();
    let registry = ServerRegistry::default();
    let path = dir.join("launcher-console.jsonl");
    for expected in 1..=2 {
        fs::create_dir(&path).unwrap();
        for _ in 0..3 {
            registry.log("Aurora", &dir, "stdout", "live", &None);
        }
        fs::remove_dir(&path).unwrap();
        registry.log("Aurora", &dir, "stdout", "saved", &None);
        fs::remove_file(&path).unwrap();
        let logs = registry.logs.lock().unwrap();
        let rows = &logs["Aurora"];
        assert_eq!(rows.iter().filter(|row| row.stream == "launcher").count(), expected);
        assert_eq!(rows.iter().filter(|row| row.message == "live").count(), 3 * expected);
    }
    cleanup(&dir);
}

#[cfg(windows)]
#[test]
fn aurora_server_stays_busy_until_final_console_publication() {
    run(async {
        let dir = fixture_directory();
        let registry = Arc::new(ServerRegistry::default());
        let id = uuid::Uuid::new_v4().to_string();
        let mut command = Command::new("powershell.exe");
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
            "[void][Console]::ReadLine(); exit 0"]);
        registry.spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25570), command, None, || Ok(())).unwrap();
        let entry = registry.process(&id).unwrap().unwrap();
        let busy = entry.stdin.lock().await;
        entry.kill.try_send(()).unwrap();
        wait_for(|| !dir.join(format!("{id}.json")).exists()).await;
        assert!(registry.any_running());
        drop(busy);
        wait_for(|| !registry.any_running()).await;
        assert!(registry.logs.lock().unwrap()[&id].iter().any(|row| row.message.contains("服务端已退出")));
        cleanup(&dir);
    });
}

#[test]
fn aurora_server_is_invisible_until_all_initial_files_are_ready() {
    let root = fixture_directory();
    let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
    let mut value = definition();
    value.settings.port = 25570;
    let dir = server_directory(&state, &value.id).unwrap();
    let target = dir.clone();
    let (seen, observed) = std::sync::mpsc::channel();
    crate::test_points::hook(&root, "server-definition", move || {
        seen.send(target.exists()).unwrap();
    });
    let pending = prepare_server(&state, &value).unwrap();
    assert!(!observed.try_recv().expect("missing server-definition hook"), "a partial server was published");
    assert_eq!(pending.path(), dir);
    assert!(properties(&dir).unwrap().contains("server-port=25570"));
    assert!(fs::read_to_string(dir.join("eula.txt")).unwrap().contains("eula=false"));
    assert_eq!(load_definition(&dir).unwrap().id, value.id);
    drop(pending);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aurora_review_retry_stop_only_before_delivery() {
    use std::{io, pin::Pin, task::{Context, Poll}};
    struct Writer {
        accepted: Vec<u8>,
        first: usize,
        rejected: bool,
    }
    impl tokio::io::AsyncWrite for Writer {
        fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            if !self.rejected {
                if self.first > 0 && self.accepted.is_empty() {
                    let n = self.first;
                    self.accepted.extend_from_slice(&buf[..n]);
                    return Poll::Ready(Ok(n));
                }
                self.rejected = true;
                return Poll::Ready(Err(io::ErrorKind::WouldBlock.into()));
            }
            self.accepted.extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    run(async {
        for first in [2, 0] {
            let mut writer = Writer { accepted: Vec::new(), first, rejected: false };
            let result = ServerRegistry::write_line(&mut writer, "stop", true).await;
            if first == 0 {
                result.unwrap();
                assert_eq!(writer.accepted, b"stop\n");
            } else {
                assert!(result.is_err());
                assert_eq!(writer.accepted, b"st");
            }
        }
    });
}

#[cfg(windows)]
#[test]
fn aurora_review_registered_server_with_pending_marker_is_recoverable() {
    run(async {
        let (dir, state, value) = settings_fixture();
        let records = server_records(&state).unwrap();
        let marker = crate::processes::spawn_reservation::reserve(&records, &value.id).unwrap();
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60"])
            .creation_flags(0x08000000).kill_on_drop(true).spawn().unwrap();
        let record = ServerRecord {
            server_id: value.id.clone(), directory: Some(dir.canonicalize().unwrap()),
            pid: child.id().unwrap(), created: child_created(&child).unwrap(),
            bind_address: "127.0.0.1".parse().unwrap(), port: 25570,
        };
        let path = records.join(format!("{}.json", value.id));
        fs::write(&path, b"{").unwrap();
        assert!(check_previous_server(&state, &value.id).is_err());
        assert!(marker.exists());
        let mut incomplete = serde_json::to_value(&record).unwrap();
        for directory in [serde_json::Value::Null, serde_json::json!(dir.join("Aurora"))] {
            incomplete["directory"] = directory;
            fs::write(&path, serde_json::to_vec(&incomplete).unwrap()).unwrap();
            assert_eq!(check_previous_server(&state, &value.id).unwrap_err(), PROCESS_UNVERIFIED);
            assert!(marker.exists());
        }
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let registry = ServerRegistry::default();
        let info = server_info(&state, &registry, value.clone()).unwrap();
        assert_eq!(info.pid, Some(record.pid));
        assert!(!marker.exists());
        stop_managed_server_for_state(None, &state, &registry, &value.id, true, None).await.unwrap();
        child.wait().await.unwrap();
        assert!(!path.exists());
        let root = state.data_dir.clone();
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn aurora_review_console_failure_survives_exit_and_ring_overflow() {
    let (dir, state, value) = settings_fixture();
    let registry = ServerRegistry::default();
    let path = dir.join("launcher-console.jsonl");
    fs::create_dir(&path).unwrap();
    let warning = || serde_json::to_value(server_info(&state, &registry, value.clone()).unwrap()).unwrap()["consoleSaveFailed"].clone();
    registry.log(&value.id, &dir, "launcher", "Aurora exited", &None);
    assert_eq!(warning(), true);
    for _ in 0..501 {
        registry.log(&value.id, &dir, "stdout", "Aurora", &None);
    }
    assert_eq!(warning(), true);
    fs::remove_dir(&path).unwrap();
    registry.log(&value.id, &dir, "stdout", "saved", &None);
    assert_eq!(warning(), false);
    let root = state.data_dir.clone();
    drop(state);
    fs::remove_dir_all(root).unwrap();
}
