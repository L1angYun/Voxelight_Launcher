use crate::{
    game_launch::{append_version_launch_arguments, build_classpath, cancellable_account_check, expand, extract_natives, jvm_response_file, launch_proxy_args, launcher_jvm_options, legacy_session, logging_argument, materialize_legacy_assets, metadata_jvm_arguments, prepare_launch_install_and_java, prepare_natives, read_arguments, with_launch_preparation},
    game_libraries::{library_download, library_download_with_source, library_download_with_source_resolved, maven_path, resolve_library_download},
    installed_versions::{scan_versions, scan_versions_at_root, scan_versions_with_data_dir},
    instance_paths::{game_directory, version_instance_for_launch},
    java_runtimes::{JAVA_EXECUTABLE, JAVA_RUNTIME_INDEX, JavaConstraint, JavaMismatch, JavaUse, java_constraint, java_install_result, java_major, java_preference_warning, java_probe_command, java_runtime_index, name_java_pin_source, needs_official_install, parse_java_version_output, pick_configured_java, pick_java, validate_java_heap},
    jvm_arguments::custom_jvm_arguments, launcher_log::graphics_backend_line, lwjgl::lwjgl_load_race,
    manifests::{cache_manifest, cache_verified_profile, clear_test_active_data_dir, manifest_cache_file, manifest_with_resolver, read_cached_manifests_sync, read_manifest_cache, read_manifest_cache_sync, record_active_data_dir, verified_profile_bytes, verified_profile_path, verify_bytes_against_manifests},
    merged_profile::{merge_chain, merge_metadata},
    metadata_fetch::{TransferError, fetch_bytes_candidates_resolved, fetch_bytes_once, fetch_loader_versions_resolved, fetch_official_installer_sha1_resolved, missing_on_service},
    minecraft::*,
    parts::range_server::{RangeServer, Scripted},
    process_output::next_process_line,
    quick_play::{append_direct_connect, server_parts},
    sources::{BMCLAPI_HOST, BMCLAPI_ORIGIN, MAX_MANIFEST_BYTES, METADATA_TOO_LARGE, download_url_candidates, mapped_bmclapi_url, parse_json, parse_manifest, validate_manifest, validate_mirror_file_redirect},
    storage::{VERSION_PROFILE_BYTES, process_path_text},
    verified_downloads::{file_valid, candidate_label, download_once, ensure_download_with_control, ensure_download_with_source_and_control, ensure_download_with_source_and_control_resolved, part_root_for, strict_loader_download},
    version_profiles::{is_official_id_in_allowed_manifests, move_profile_to_vacant_path, official_metadata, official_metadata_at_paths_with_prefetched, official_metadata_with_resolver, resolve_local_chain, resolve_local_metadata, resolve_metadata_with_source},
};
use sha1::Sha1;
use sha2::Digest;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::io::BufReader;

#[test]
fn custom_jvm_paths_keep_backslashes_and_group_quotes() {
    let args = custom_jvm_arguments(
        r#"-Dfoo=C:\a\b -Dconfig="a b" '-Dother=c d' -Dquote=\"hi\""#,
    ).unwrap();
    assert_eq!(args, [r"-Dfoo=C:\a\b", "-Dconfig=a b", "-Dother=c d", r#"-Dquote="hi""#]);
    // Older entries used doubled separators, quoted or unquoted, or quoted single separators.
    for old in [r"-Dfoo=C:\\a\\b", r#""-Dfoo=C:\\a\\b""#, r#""-Dfoo=C:\a\b""#, r"'-Dfoo=C:\a\b'"] {
        let args = custom_jvm_arguments(old).unwrap();
        assert_eq!(args[0].replace(r"\\", r"\"), r"-Dfoo=C:\a\b");
    }
    assert!(custom_jvm_arguments("-Dkey='unfinished").is_err());
    assert!(custom_jvm_arguments("-Dkey=\"unfinished").is_err());
}

#[test]
fn custom_jvm_quotes_follow_backslash_runs_and_keep_apostrophes_in_words() {
    // An even run of backslashes before a quote is literal backslashes; the quote still closes.
    let args = custom_jvm_arguments(r#"-Ddir="C:\My Files\\" -Dnext=1"#).unwrap();
    assert_eq!(args, [r"-Ddir=C:\My Files\", "-Dnext=1"]);
    // An odd run keeps a literal quote.
    assert_eq!(custom_jvm_arguments(r#"-Dq="a\\\"b""#).unwrap(), [r#"-Dq=a\"b"#]);
    // An apostrophe inside a word is part of it.
    assert_eq!(custom_jvm_arguments(r"-Ddir=C:\O'Brien\mods").unwrap(), [r"-Ddir=C:\O'Brien\mods"]);
    assert_eq!(custom_jvm_arguments("-Dmsg=it's -Dx=1").unwrap(), ["-Dmsg=it's", "-Dx=1"]);
    // Grouping still works where a value starts.
    assert_eq!(custom_jvm_arguments("-Dkey='a b' '-Dother=c d'").unwrap(), ["-Dkey=a b", "-Dother=c d"]);
    assert_eq!(custom_jvm_arguments(r"-javaagent:'C:\a b\agent.jar'").unwrap(), [r"-javaagent:C:\a b\agent.jar"]);
}

#[test]
fn single_quoted_jvm_path_components_and_path_lists_keep_word_apostrophes() {
    let args = custom_jvm_arguments(
        r"-Ddir=C:\'My Files'\mods -Dlist=C:/O'Brien/'Game Files';'D:\More Mods' -Dname=it's",
    ).unwrap();
    assert_eq!(args, [
        r"-Ddir=C:\My Files\mods", r"-Dlist=C:/O'Brien/Game Files;D:\More Mods", "-Dname=it's",
    ]);
}

#[test]
fn custom_jvm_selectors_are_rejected_on_save_and_launch() {
    for option in ["-jar", "-cp", "-classpath", "--class-path", "--module-path", "-p", "--module", "-m"] {
        for text in [format!("{option}=target"), option.to_owned()] {
            assert!(crate::memory::validate_changed_heap_arguments("", &text).is_err(), "{text}");
            assert!(custom_jvm_arguments(&text).is_err(), "{text}");
        }
    }
    assert!(custom_jvm_arguments("-Dkey=--module=target --add-opens=a/b=c").is_ok());
}

#[test]
fn jvm_templates_reject_game_credentials() {
    for key in ["auth_access_token", "auth_session", "clientid", "auth_xuid", "user_properties"] {
        let variables = HashMap::from([(key.to_owned(), "game-only".to_owned())]);
        let template = format!("-Dproperty=${{{key}}}");
        let metadata = json!({"arguments":{"jvm":[{"value":[template]}]}});
        let result = metadata_jvm_arguments(&metadata, &variables, Path::new("natives"), "");
        assert!(result.unwrap_err().contains("尚未支持的变量"), "{key}");
    }
}

#[test]
fn version_jvm_arguments_cannot_override_the_selected_heap() {
    let parent = json!({"arguments":{"jvm":["-Xmx8192M", "-Dkeep=true"]}});
    let child = json!({"arguments":{"jvm":[
        {"value":["-Xms1G", "-XX:MaxHeapSize=4G", "-XX:InitialHeapSize=2G", "-XX:MinHeapSize=1G"]},
        "${version_name}", "-Dchild=true"
    ]}});
    let metadata = merge_metadata(&parent, &child).unwrap();
    let variables = HashMap::from([("version_name".into(), "-Xmx16G".into())]);
    let args = metadata_jvm_arguments(&metadata, &variables, Path::new("natives"), "").unwrap();
    assert_eq!(args, ["-Dkeep=true", "-Dchild=true"]);
}

#[test]
fn aurora_display_name_only_changes_an_existing_game_version_type() {
    let variables = HashMap::from([
        ("version_name".into(), "Aurora".into()),
        ("version_type".into(), "release".into()),
    ]);
    for (game, expected) in [
        (json!({"arguments":{"game":["--version","${version_name}","--versionType","${version_type}"]}}), Some("Voxelight")),
        (json!({"minecraftArguments":"--version Aurora --versionType snapshot"}), Some("snapshot / Voxelight")),
        (json!({"minecraftArguments":"--version Aurora --versionType Voxelight"}), Some("Voxelight")),
        (json!({"arguments":{"game":["--version","Aurora"]}}), None),
    ] {
        let mut metadata = game;
        metadata["mainClass"] = json!("example.Main");
        let mut args = Vec::new();
        let count = append_version_launch_arguments(
            &crate::models::Config::default(), None, &metadata, &variables, Path::new("natives"),
            "client.jar", None, None, &mut args,
        ).unwrap();
        let actual = &args[count..args.len() - 4];
        assert_eq!(&actual[..3], ["example.Main", "--version", "Aurora"]);
        if let Some(label) = expected {
            assert_eq!(&actual[3..], ["--versionType", label]);
        } else {
            assert_eq!(actual.len(), 3);
        }
    }
}

#[test]
fn modern_extensions_keep_legacy_game_and_jvm_arguments() {
    block_on(async {
        let directory = source_test_directory("legacy-extensions");
        let state = source_test_state(&directory);
        let config = state.snapshot().unwrap().config;
        let parent = json!({
            "mainClass": "example.Main",
            "minecraftArguments": "--username ${auth_player_name} --version 'old game'"
        });
        let variables = HashMap::from([
            ("auth_player_name".into(), "Aurora".into()),
            ("classpath".into(), "client.jar".into()),
            ("natives_directory".into(), "natives".into()),
        ]);
        for (child, jvm, game) in [
            (json!({"arguments":{"jvm":[],"game":[]}}), vec![], vec![]),
            (json!({"arguments":{"jvm":["-Dextra=true"],"game":["--extra"]}}),
                vec!["-Dextra=true"], vec!["--extra"]),
        ] {
            let metadata = merge_metadata(&parent, &child).unwrap();
            let mut args = Vec::new();
            let count = append_version_launch_arguments(
                &config, None, &metadata, &variables, Path::new("natives"),
                "client.jar", None, None, &mut args,
            ).unwrap();
            let mut expected = vec!["-Djava.library.path=natives", "-cp", "client.jar"];
            expected.extend(jvm);
            assert_eq!(&args[..count], expected);
            let mut expected = vec!["example.Main", "--username", "Aurora", "--version", "old game"];
            expected.extend(game);
            assert_eq!(&args[count..args.len() - 4], expected);
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn legacy_game_session_includes_token_and_undashed_uuid() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("legacy-session");
        let state = source_test_state(&directory);
        let config = state.snapshot().unwrap().config;
        let metadata = json!({
            "id": "1.6.4", "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name} --session ${auth_session}"
        });
        for token in ["online", "0"] {
            let variables = HashMap::from([
                ("auth_player_name".into(), "Aurora".into()),
                ("auth_session".into(), legacy_session(token, "00112233-4455-6677-8899-aabbccddeeff")),
            ]);
            let mut args = Vec::new();
            let count = append_version_launch_arguments(
                &config, None, &metadata, &variables, &directory, "client.jar",
                None, None, &mut args,
            ).unwrap();
            assert_eq!(&args[count + 1..count + 4], ["--username", "Aurora", "--session"]);
            assert_eq!(args[count + 4], format!("token:{token}:00112233445566778899aabbccddeeff"));
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn template_values_are_inserted_once() {
    let variables = HashMap::from([
        ("game_directory".into(), "Pack ${old} ${other}".into()),
        ("other".into(), "value".into()),
    ]);
    assert_eq!(expand("${game_directory}${other}", &variables).unwrap(), "Pack ${old} ${other}value");
    for template in ["${old}", "${game_directory}${old}", "${other"] {
        assert!(expand(template, &variables).is_err());
    }
}

#[test]
fn legacy_assets_repair_partial_copies_without_replacing_custom_resources() {
    let root = source_test_directory("legacy-assets");
    let game = root.join("instance");
    let virtual_dir = root.join("assets/virtual/legacy");
    let resources = game.join("resources");
    let bytes = b"original";
    let hash = format!("{:x}", Sha1::digest(bytes));
    let source = root.join(format!("assets/objects/{}/{hash}", &hash[..2]));
    let index = root.join("assets/indexes/legacy.json");
    let metadata = json!({"assetIndex":{"id":"legacy"}});
    for dir in [source.parent().unwrap(), index.parent().unwrap(), &virtual_dir, &resources] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(&source, bytes).unwrap();
    fs::write(&index, json!({"virtual":true,"map_to_resources":true,
        "objects":{"sound":{"hash":hash,"size":bytes.len()}}
    }).to_string()).unwrap();
    let asset = virtual_dir.join("sound");
    let resource = resources.join("sound");
    fs::write(&asset, b"damaged!").unwrap();
    fs::write(&resource, b"orig").unwrap();
    fs::hard_link(&resource, root.join("old")).unwrap();
    assert_eq!(materialize_legacy_assets(&metadata, &root, &game).unwrap(), virtual_dir);
    assert_eq!(fs::read(&asset).unwrap(), bytes);
    assert_eq!(fs::read(&resource).unwrap(), bytes);
    assert_eq!(fs::read(root.join("old")).unwrap(), b"orig");
    for custom in ["different", "personal", "mine"] {
        fs::write(&resource, custom).unwrap();
        fs::write(&asset, []).unwrap();
        materialize_legacy_assets(&metadata, &root, &game).unwrap();
        assert_eq!(fs::read(&resource).unwrap(), custom.as_bytes());
        assert_eq!(fs::read(&asset).unwrap(), bytes);
    }
    fs::write(&resource, []).unwrap();
    fs::write(&source, b"changed!").unwrap();
    assert!(materialize_legacy_assets(&metadata, &root, &game).is_err());
    assert!(fs::read(&resource).unwrap().is_empty());
    assert_eq!(crate::parts::file_count(&resources), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn semicolons_cannot_split_classpath_entries() {
    let directory = source_test_directory("classpath");
    let result = build_classpath(&json!({"libraries":[]}), &directory, "Pack;Old");
    let error = crate::errors::expected(result.unwrap_err());
    assert_eq!(error.code, "launch.classpathSeparator");
    assert!(error.params["path"].as_str().unwrap().ends_with("Pack;Old.jar"));
    assert_eq!(crate::storage::validate_version_folder_name("Pack;Old").unwrap_err(),
        crate::errors::INSTANCE_FOLDER_NAME_INVALID);
}

#[test]
fn quick_play_and_legacy_accept_bracketed_ipv6_with_default_port() {
    let metadata = json!({"arguments":{"game":[{"rules":[{"features":{"is_quick_play_multiplayer":true}}]}]}});
    for endpoint in ["[::1]", "[::1]:25565"] {
        let mut args = Vec::new();
        append_direct_connect(&mut args, &metadata, endpoint).unwrap();
        assert_eq!(args, ["--quickPlayMultiplayer", "[::1]:25565"]);
        args.clear();
        append_direct_connect(&mut args, &json!({}), endpoint).unwrap();
        assert_eq!(args, ["--server", "::1", "--port", "25565"]);
    }
}

#[test]
fn version_only_reservation_applies_matching_instance_guards() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("reservation");
        fs::create_dir_all(directory.join("game")).unwrap();
        let state = source_test_state(&directory);
        state.update(|data| {
            data.instances.push(Instance {
                id: "version-instance".into(), kind: "version".into(), version_id: "Pack".into(),
                game_directory: data.config.game_directory.clone(),
                issue: Some("metadataInvalid".into()), ..Default::default()
            });
            Ok(())
        }).unwrap();
        let task = state.control.reserve_launch("Pack", None).unwrap();
        let blocked = with_launch_preparation(&state, &task, "Pack", None, |_| async { Ok(()) }).await;
        assert_eq!(blocked.unwrap_err(), format!("{}metadataInvalid", crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX));
        state.update(|data| { data.instances[0].issue = None; Ok(()) }).unwrap();
        let task = state.control.reserve_launch("Pack", None).unwrap();
        with_launch_preparation(&state, &task, "Pack", None, |_| async { Ok(()) }).await.unwrap();
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

fn stalled_m04_response(
    write_headers_and_prefix: bool,
) -> (
    String,
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (seen_request, request) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = [0u8; 1024];
        assert!(socket.read(&mut request).unwrap() > 0);
        if write_headers_and_prefix {
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\na").unwrap();
        }
        seen_request.send(()).unwrap();
        released.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    (address, request, release, server)
}

fn m04_part_exists(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|dir| dir.flatten().any(|entry| {
        entry.path().extension().is_some_and(|extension| extension == "part")
    }))
}

#[test]
fn m04_cancellation_interrupts_stalled_headers_and_body() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut observations = Vec::new();
        for (label, partial) in [("headers", false), ("body", true)] {
            let directory = source_test_directory(&format!("m04-{label}"));
            let (address, request, release, server) = stalled_m04_response(partial);
            let client = crate::storage::test_client();
            let fixture = Download {
                path: directory.join("fixture.jar"),
                url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
                sha1: format!("{:x}", Sha1::digest(b"abc")),
                size: Some(3),
            };
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let resolve = |url: &str| TestServer::resolve(&address, url);
            let download = download_once(&client, &fixture, &fixture.url, DownloadPolicy::Foreground(&control), &resolve);
            tokio::pin!(download);
            let cancellation = async {
                tokio::time::timeout(Duration::from_secs(2), request).await.unwrap().unwrap();
                if partial {
                    tokio::time::timeout(Duration::from_secs(2), async {
                        while !m04_part_exists(&directory) {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }).await.unwrap();
                }
                control.cancel(&task);
            };
            use futures_util::future::{select, Either};
            match select(download.as_mut(), Box::pin(cancellation)).await {
                Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
                Either::Right(((), _)) => {}
            };
            let result = tokio::time::timeout(Duration::from_millis(250), &mut download).await;
            let timed_out = result.is_err();
            let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.to_string().contains("任务已取消")));
            let part_left = m04_part_exists(&directory);
            eprintln!("M04_STALL {label} promptly_cancelled={promptly_cancelled} part_left={part_left}");
            release.send(()).unwrap();
            server.join().unwrap();
            // Baseline completes when the peer eventually closes; drain it before cleaning.
            if timed_out {
                let _ = download.await;
            }
            fs::remove_dir_all(directory).unwrap();
            observations.push((label, promptly_cancelled, part_left));
        }
        assert_eq!(observations, [("headers", true, false), ("body", true, false)]);
    });
}

#[test]
fn foreground_manifest_and_sidecar_cancel_before_fallback() {
    block_on(async {
        for request in ["manifest", "sidecar", "java"] {
            let directory = source_test_directory("cancel-metadata");
            let state = source_test_state(&directory);
            let (address, requested, release, server) = stalled_m04_response(request != "manifest");
            let requests = AtomicUsize::new(0);
            let resolve = |url: &str| {
                requests.fetch_add(1, Ordering::Relaxed);
                TestServer::resolve(&address, url)
            };
            let id = state.control.begin("install", "fixture", "Fixture").unwrap();
            let fetch = async {
                if request == "java" {
                    java_runtime_index(&state, "java-runtime-gamma", "auto", &resolve).await.map(|_| ())
                } else if request == "sidecar" {
                    let library = json!({"name": "org.example:demo:1"});
                    library_download_with_source_resolved(&state, &library, &directory, "auto", &resolve).await.map(|_| ())
                } else {
                    resolve_metadata_resolved(&state, "fixture", &directory, "auto", &resolve).await.map(|_| ())
                }
            };
            let cancel = async {
                requested.await.unwrap();
                state.control.cancel(&id);
            };
            let result = tokio::time::timeout(Duration::from_secs(1), futures_util::future::join(fetch, cancel)).await;
            release.send(()).unwrap();
            server.join().unwrap();
            assert_eq!(result.unwrap().0.unwrap_err(), crate::downloads::CANCELLED);
            assert_eq!(requests.load(Ordering::Relaxed), 1);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        }
    });
}

#[test]
fn cancelling_a_stalled_account_check_ends_the_launch_but_lets_the_check_finish() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("account-check");
        let state = source_test_state(&directory);
        let id = state.control.begin("launch", "fixture", "Fixture").unwrap();
        let (started, stalled) = tokio::sync::oneshot::channel();
        let (release, answer) = tokio::sync::oneshot::channel::<()>();
        let (finished, saved) = tokio::sync::oneshot::channel();
        let check = async move {
            started.send(()).unwrap();
            let _ = answer.await;
            // Stands in for a rotated token that must still be saved.
            finished.send(()).unwrap();
            Err::<(), String>("无法验证账号会话，请检查网络或重新登录".into())
        };
        let cancel = async {
            stalled.await.unwrap();
            state.control.cancel(&id);
        };
        let launch = cancellable_account_check(&state.control, |_| check);
        let result = tokio::time::timeout(Duration::from_secs(2), futures_util::future::join(launch, cancel)).await;
        assert_eq!(result.expect("cancel did not end the wait").0.unwrap_err(), crate::downloads::CANCELLED);
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), saved).await.unwrap().unwrap();
        state.control.finish(&id, Some("cancelled"));
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn m04_cancelling_a_stalled_checked_metadata_fetch_leaves_no_new_profile() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("m04-json");
        let (address, requested, release, server) = stalled_m04_response(false);
        let client = crate::storage::test_client();
        let fixture = Download {
            path: directory.join("metadata.json"),
            url: "https://piston-meta.mojang.com/v1/packages/fixture/metadata.json".into(),
            sha1: format!("{:x}", Sha1::digest(b"{}")),
            size: Some(2),
        };
        let control = crate::downloads::DownloadControl::default();
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        let resolve = |url: &str| TestServer::resolve(&address, url);
        let fetch = ensure_json_download_with_source_and_control_resolved(
            Ok(&client), &fixture, "official", Some(&control), &resolve, |_| Ok(()),
        );
        tokio::pin!(fetch);
        let cancel = async {
            tokio::time::timeout(Duration::from_secs(2), requested).await.unwrap().unwrap();
            control.cancel(&task);
        };
        use futures_util::future::{select, Either};
        match select(fetch.as_mut(), Box::pin(cancel)).await {
            Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
            Either::Right(((), _)) => {}
        };
        let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
        let timed_out = result.is_err();
        let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
        release.send(()).unwrap();
        server.join().unwrap();
        if timed_out {
            let _ = fetch.await;
        }
        let installed = fixture.path.exists();
        eprintln!("M04_JSON promptly_cancelled={promptly_cancelled} installed={installed}");
        assert!(promptly_cancelled);
        assert!(!installed);
    });
}

#[test]
fn m04_fail_fast_drops_its_open_sibling_and_removes_the_part_file() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("m04-sibling");
        let (address, request, release, server) = stalled_m04_response(true);
        let client = crate::storage::test_client();
        let fixture = Download {
            path: directory.join("fixture.jar"),
            url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
            sha1: format!("{:x}", Sha1::digest(b"abc")),
            size: Some(3),
        };
        let resolve = |url: &str| TestServer::resolve(&address, url);
        let in_flight = download_once(&client, &fixture, &fixture.url, DownloadPolicy::Uncapped, &resolve);
        let sibling = async {
            tokio::time::timeout(Duration::from_secs(2), request).await.unwrap().unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while !m04_part_exists(&directory) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }).await.unwrap();
            Err::<(), TransferError>("synthetic sibling verification failure".into())
        };
        let result = futures_util::future::try_join(in_flight, sibling).await;
        assert_eq!(result.unwrap_err().to_string(), "synthetic sibling verification failure");
        let part_left = m04_part_exists(&directory);
        let installed = fixture.path.exists();
        eprintln!("M04_SIBLING part_left={part_left} installed={installed}");
        release.send(()).unwrap();
        server.join().unwrap();
        fs::remove_dir_all(directory).unwrap();
        assert!(!part_left);
        assert!(!installed);
    });
}

#[test]
fn m07_child_reader_drops_an_oversized_record_without_losing_the_next_line() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut source = Vec::from([b'x'; 64 * 1024 + 19]);
        source.extend_from_slice(b"\r\nfollowing valid line\r\n");
        let mut reader = tokio::io::BufReader::with_capacity(13, source.as_slice());
        let first = next_process_line(&mut reader).await.unwrap().unwrap();
        assert!(first.len() < 256 && !first.contains("xxxxxxxx"));
        assert_eq!(next_process_line(&mut reader).await.unwrap().as_deref(), Some("following valid line"));
        assert_eq!(next_process_line(&mut reader).await.unwrap(), None);
    });
}

#[test]
fn m07_unusable_native_metadata_does_not_create_an_extraction_directory() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = fixture.path();
    let natives = root.join("owned-new-run");
    let failure = extract_natives(&serde_json::json!({}), root, &natives);
    let scratch_exists = natives.exists();
    assert!(failure.is_err());
    assert!(!scratch_exists, "aborted native preparation left an extraction directory");
}

#[test]
fn m07_native_extraction_rejects_links_traversal_and_expansion_before_writing() {
    use std::io::Write;
    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    for (case, expected) in [
        ("link", "符号链接"),
        ("relative", "越界"),
        ("declared-size", "解压超出大小限制"),
    ] {
        let fixture = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let root = fixture.path();
        let payload = root.join("libraries/fixture");
        fs::create_dir_all(&payload).unwrap();
        let mut archive = ZipWriter::new(fs::File::create(payload.join("natives.jar")).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        match case {
            "link" => archive.add_symlink("native.dll", "other-fixture.dll", options).unwrap(),
            "relative" => {
                archive.start_file("../owned-outside-marker.dll", options).unwrap();
                archive.write_all(b"fixture").unwrap();
            }
            "declared-size" => {
                archive.start_file("native.dll", options).unwrap();
                let block = vec![0; 1024 * 1024];
                for _ in 0..128 {
                    archive.write_all(&block).unwrap();
                }
                archive.write_all(&[0]).unwrap();
            }
            _ => unreachable!(),
        }
        drop(archive.finish().unwrap());
        let metadata = json!({"libraries":[{
            "natives":{"windows":"test-native"},
            "downloads":{"classifiers":{"test-native":{
                "url":"https://libraries.minecraft.net/fixture/natives.jar",
                "path":"fixture/natives.jar",
                "sha1":"1111111111111111111111111111111111111111",
                "size":1,
            }}}
        }]});
        let natives = root.join("owned-native-destination");
        let error = extract_natives(&metadata, root, &natives).unwrap_err();
        assert!(error.contains(expected), "{case}: {error}");
        assert_eq!(crate::parts::file_count(&natives), 0, "{case}");
        assert!(!root.join("owned-outside-marker.dll").exists(), "{case}");
    }
}

/// A game folder with one library to unpack and one that the game unpacks itself.
fn native_fixture() -> (crate::staging::StagingDirectory, PathBuf, PathBuf, Value) {
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let root = fixture.path().to_owned();
    let libraries = root.join("libraries/fixture");
    fs::create_dir_all(&libraries).unwrap();
    for (jar, entry) in [("old.jar", "native.dll"), ("own.jar", "windows/x64/org/fixture/own.dll")] {
        let mut archive = ZipWriter::new(fs::File::create(libraries.join(jar)).unwrap());
        archive.start_file(entry, SimpleFileOptions::default()).unwrap();
        archive.write_all(b"library").unwrap();
        archive.finish().unwrap();
    }
    let file = |jar: &str| json!({
        "url": format!("https://libraries.minecraft.net/fixture/{jar}"),
        "path": format!("fixture/{jar}"),
        "sha1": "1111111111111111111111111111111111111111",
        "size": 1,
    });
    let metadata = json!({"libraries": [
        {"name": "fixture:old:1", "natives": {"windows": "test"}, "downloads": {"classifiers": {"test": file("old.jar")}}},
        {"name": "fixture:own:1:natives-windows", "downloads": {"artifact": file("own.jar")}},
    ]});
    let game = root.join("versions/game");
    fs::create_dir_all(&game).unwrap();
    (fixture, root, game, metadata)
}

#[test]
fn a_start_uses_the_library_files_of_the_one_before() {
    let (_fixture, root, game, metadata) = native_fixture();
    let start = || crate::process_output::LaunchScratch::create(&game).unwrap();
    let first = {
        let scratch = start();
        let natives = prepare_natives(&metadata, &root, &scratch).unwrap();
        assert_eq!(fs::read(natives.join("native.dll")).unwrap(), b"library");
        // What the game and its mods unpack while they run.
        for name in ["own.dll", "jna123.dll", "jna123.dll.x"] {
            fs::write(natives.join(name), b"unpacked").unwrap();
        }
        fs::create_dir(natives.join("mod")).unwrap();
        fs::write(natives.join("mod/native.dll"), b"unpacked").unwrap();
        natives
    };
    assert!(first.join("own.dll").is_file(), "the folder stays after the game");
    let scratch = start();
    // Nothing may write a library that has not changed: a file that is new to a virus
    // scanner takes longer to load, and LWJGL crashes when a thread ends meanwhile.
    #[cfg(windows)]
    let _loaded = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::File::options().read(true).share_mode(1).open(first.join("native.dll")).unwrap()
    };
    assert_eq!(prepare_natives(&metadata, &root, &scratch).unwrap(), first);
    let mut names: Vec<_> = fs::read_dir(&first).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["native.dll", "own.dll"], "other files go, as they did before");
}

#[test]
fn a_changed_library_file_is_put_right_or_left_for_the_game_that_holds_it() {
    let (_fixture, root, game, metadata) = native_fixture();
    let start = || crate::process_output::LaunchScratch::create(&game).unwrap();
    let running = start();
    let kept = prepare_natives(&metadata, &root, &running).unwrap();
    fs::write(kept.join("native.dll"), b"changed").unwrap();
    fs::write(kept.join("mod.dll"), b"in use by the other game").unwrap();
    let second = start();
    assert_eq!(prepare_natives(&metadata, &root, &second).unwrap(), kept);
    assert_eq!(fs::read(kept.join("native.dll")).unwrap(), b"library");
    assert!(kept.join("mod.dll").is_file(), "another game may need it");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        fs::write(kept.join("native.dll"), b"changed").unwrap();
        let _loaded = fs::File::options().read(true).share_mode(1).open(kept.join("native.dll")).unwrap();
        let third = start();
        let own = prepare_natives(&metadata, &root, &third).unwrap();
        assert_ne!(own, kept);
        assert_eq!(fs::read(own.join("native.dll")).unwrap(), b"library");
        drop(third);
        assert!(!own.exists(), "a folder of its own goes with the start");
    }
}

#[test]
fn other_libraries_get_a_folder_of_their_own() {
    let (_fixture, root, game, metadata) = native_fixture();
    let prepare = |metadata: &Value| {
        let scratch = crate::process_output::LaunchScratch::create(&game).unwrap();
        prepare_natives(metadata, &root, &scratch).unwrap()
    };
    let first = prepare(&metadata);
    let mut updated = metadata.clone();
    updated["libraries"][1]["name"] = json!("fixture:own:2:natives-windows");
    let second = prepare(&updated);
    assert_ne!(first, second);
    // Two versions can share one game folder and take turns.
    assert!(first.join("native.dll").is_file());
    let custom = first.with_file_name("natives-custom");
    fs::create_dir(&custom).unwrap();
    for folder in [&first, &custom] {
        crate::staging::age_directory(folder, std::time::Duration::from_secs(31 * 24 * 60 * 60));
    }
    prepare(&updated);
    assert!(!first.exists(), "unused for a month");
    assert!(custom.is_dir() && second.is_dir());
}

#[test]
fn m08_scan_rejects_oversized_version_profile_before_parsing_it() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = fixture.path();
    let profile = root.join("versions/test-release");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("test-release.jar"), []).unwrap();
    let json = profile.join("test-release.json");
    let mut bytes = br#"{"id":"test-release","mainClass":"net.minecraft.client.main.Main"}"#.to_vec();
    bytes.resize(8 * 1024 * 1024 + 1, b' ');
    std::fs::write(&json, &bytes).unwrap();
    let versions = scan_versions(&Config { game_directory: root.to_string_lossy().into_owned(), ..Config::default() });
    assert_eq!(versions.len(), 1);
    assert!(!versions[0].launchable);
    assert!(versions[0].reason.as_deref().unwrap().contains("8 MiB"));
}

struct TestServer {
    address: String,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn new(routes: &[(&str, u16, &[u8])]) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let routes = Arc::new(std::sync::Mutex::new(
            routes
                .iter()
                .map(|(path, status, body)| ((*path).to_owned(), (*status, body.to_vec())))
                .collect::<HashMap<_, _>>(),
        ));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread = {
            let routes = routes.clone();
            let requests = requests.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_read_timeout(Some(Duration::from_secs(2)))
                                .unwrap();
                            let mut request = Vec::new();
                            let mut buffer = [0u8; 2048];
                            while request.len() < 16 * 1024
                                && !request.windows(4).any(|bytes| bytes == b"\r\n\r\n")
                            {
                                match std::io::Read::read(&mut stream, &mut buffer) {
                                    Ok(0) | Err(_) => break,
                                    Ok(count) => request.extend_from_slice(&buffer[..count]),
                                }
                            }
                            let request = String::from_utf8_lossy(&request);
                            let target = request
                                .lines()
                                .next()
                                .and_then(|line| line.split_whitespace().nth(1))
                                .unwrap_or("/")
                                .to_owned();
                            requests.lock().unwrap().push(target.clone());
                            let (status, body) = routes
                                .lock()
                                .unwrap()
                                .get(&target)
                                .cloned()
                                .unwrap_or((404, b"not found".to_vec()));
                            let reason = if status == 200 { "OK" } else { "Error" };
                            let location = if status == 302 {
                                format!("Location: {}\r\n", std::str::from_utf8(&body).unwrap())
                            } else {
                                String::new()
                            };
                            let header = format!(
                                "HTTP/1.1 {status} {reason}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            std::io::Write::write_all(&mut stream, header.as_bytes()).unwrap();
                            std::io::Write::write_all(&mut stream, &body).unwrap();
                            std::io::Write::flush(&mut stream).unwrap();
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            })
        };
        Self {
            address,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn resolve(address: &str, url: &str) -> String {
        let parsed = reqwest::Url::parse(url).unwrap();
        let query = parsed
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default();
        format!(
            "http://{address}/{}{}{query}",
            parsed.host_str().unwrap(),
            parsed.path()
        )
    }

    fn resolver(&self) -> impl Fn(&str) -> String + '_ {
        |url| Self::resolve(&self.address, url)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn source_test_state(directory: &Path) -> LauncherState {
    source_test_state_with_client(directory, reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap())
}

fn source_test_state_with_client(directory: &Path, client: reqwest::Client) -> LauncherState {
    fs::create_dir_all(directory).unwrap();
    LauncherState::test_fixture(
        directory.to_path_buf(),
        Persisted {
            config: Config {
                game_directory: directory.join("game").to_string_lossy().into_owned(),
                ..Config::default()
            },
            ..Persisted::default()
        },
        client,
    )
}

fn source_test_directory(label: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(format!("{label}-{}", uuid::Uuid::new_v4()))
}

#[test]
fn c7_default_jvm_options_match_the_pre_c7_baseline() {
    let config = Config::default();
    assert_eq!(config.game_proxy_mode, "system");
    let proxy = launch_proxy_args(&config, None, &[]).unwrap();
    assert_eq!(proxy, ["-Djava.net.useSystemProxies=true"]);
    let off = Config { game_proxy_mode: "off".into(), ..Config::default() };
    let off_proxy = launch_proxy_args(&off, None, &[]).unwrap();
    assert!(off_proxy.is_empty(), "explicit off adds no proxy flags: {off_proxy:?}");
    let memory = vec!["-Xmx4096M".to_string(), "-Xms1024M".to_string()];
    let options = launcher_jvm_options(memory, off_proxy, &[], || Ok("T:\\tmp".into())).unwrap();
    assert_eq!(options, ["-Xmx4096M", "-Xms1024M", "-Dfile.encoding=UTF-8", "-Djava.io.tmpdir=T:\\tmp"]);
    assert_eq!(
        jvm_response_file(&options),
        "\"-Xmx4096M\"\n\"-Xms1024M\"\n\"-Dfile.encoding=UTF-8\"\n\"-Djava.io.tmpdir=T:\\\\tmp\""
    );
    assert_eq!(jvm_response_file(&["say \"hi\"".into()]), "\"say \\\"hi\\\"\"");
}

#[test]
fn c7_instance_launcher_proxy_mode_reaches_the_response_file() {
    let config = Config {
        proxy_mode: "custom".into(),
        proxy_scheme: "http".into(),
        proxy_host: "proxy.example.invalid".into(),
        proxy_port: 8080,
        game_proxy_mode: "off".into(),
        ..Config::default()
    };
    let launcher = Instance { game_proxy_mode: Some("launcher".into()), ..Instance::default() };
    let expected = crate::network::Settings::from_config(&config).unwrap().installer_args().unwrap();
    assert!(!expected.is_empty());
    assert!(launch_proxy_args(&config, None, &[]).unwrap().is_empty(), "global off stays off");
    let proxy = launch_proxy_args(&config, Some(&launcher), &[]).unwrap();
    assert_eq!(proxy, expected, "the instance mode wins over the global one");
    let custom = vec!["-Dhttp.proxyHost=mine.invalid".to_string()];
    assert!(
        launch_proxy_args(&config, Some(&launcher), &custom).unwrap().is_empty(),
        "a user's own proxy option keeps precedence"
    );
    let options = launcher_jvm_options(vec![], proxy, &["-Dcustom=1".into()], || Ok("T".into())).unwrap();
    let text = jvm_response_file(&options);
    for flag in &expected {
        assert!(text.contains(&format!("\"{flag}\"")), "{flag} reaches the response file");
    }
    assert!(text.find("-Dfile.encoding").unwrap() < text.find(&expected[0]).unwrap());
    assert!(text.find(&expected[expected.len() - 1]).unwrap() < text.find("-Dcustom=1").unwrap());
    assert!(!text.to_ascii_lowercase().contains("password") && !text.contains('@'));
    let https = Config { proxy_scheme: "https".into(), ..config.clone() };
    assert_eq!(
        launch_proxy_args(&https, Some(&launcher), &[]),
        Err(crate::errors::network::Error::TlsInheritance.code().to_owned())
    );
}

#[test]
fn c7_launch_uses_the_extracted_jvm_option_builders() {
    let source = crate::storage::executable_source(include_str!("../game_launch.rs"));
    let (_, launch) = source.split_once("async fn launch_prepared(").unwrap();
    let (launch, _) = launch.split_once("\n}").unwrap();
    assert!(launch.contains("let managed_proxy_args = launch_proxy_args(&config, instance, &custom)?;"));
    assert!(launch.contains("let mut arguments = launcher_jvm_options(memory, managed_proxy_args, &custom,"));
    assert!(launch.contains("jvm_response_file(&arguments[..jvm_argument_count])"));
    assert!(!launch.contains("-Dfile.encoding"), "the options are built in one place");
}

#[test]
fn launch_progress_emits_java_before_complete_and_standalone_install_keeps_complete() {
    block_on(async {
        let directory = source_test_directory("launch-java-stage-order");
        let state = source_test_state(&directory.join("data"));
        let config = state.snapshot().unwrap().config;
        let sha1 = |bytes: &[u8]| format!("{:x}", Sha1::digest(bytes));
        let client = b"client".as_slice();
        let profile = serde_json::to_vec(&json!({
            "id": "fixture",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": 999, "component": "java-runtime-fixture" },
            "downloads": { "client": {
                "url": "https://piston-data.mojang.com/v1/objects/client/fixture.jar",
                "sha1": sha1(client),
                "size": client.len(),
            }},
            "libraries": []
        }))
        .unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "fixture",
            "url": "https://piston-meta.mojang.com/v1/packages/fixture.json",
            "sha1": sha1(&profile),
        })]);
        let runtime_manifest = br#"{"files":{}}"#;
        let runtime_index = serde_json::to_vec(&json!({
            "windows-x64": { "java-runtime-fixture": [{
                "version": { "name": "999.0.1" },
                "manifest": {
                    "url": "https://piston-meta.mojang.com/runtime/fixture.json",
                    "sha1": sha1(runtime_manifest),
                }
            }]}
        }))
        .unwrap();
        let runtime_index_path = format!(
            "/piston-meta.mojang.com{}",
            reqwest::Url::parse(JAVA_RUNTIME_INDEX).unwrap().path()
        );
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/fixture.json", 200, &profile),
            ("/piston-data.mojang.com/v1/objects/client/fixture.jar", 200, client),
            (&runtime_index_path, 200, &runtime_index),
            ("/piston-meta.mojang.com/runtime/fixture.json", 200, runtime_manifest),
        ]);
        let task = state.control.begin("launch", "fixture", "Fixture").unwrap();
        let error = prepare_launch_install_and_java(
            &state,
            None,
            "fixture",
            &config,
            None,
            &server.resolver(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("java -version"), "{error}");
        let stages = state.control.take_progress_stages();
        assert_eq!(stages.first().map(String::as_str), Some("metadata"), "{stages:?}");
        let download = stages
            .iter()
            .position(|stage| stage == "download")
            .expect("the install reports its download stage");
        let java = stages
            .iter()
            .position(|stage| stage == "java-runtime")
            .expect("the Java download reports its stage");
        let check = stages
            .iter()
            .position(|stage| stage == "java-check")
            .expect("the Java check must precede a possible runtime download");
        assert!(download < check && check < java, "{stages:?}");
        assert!(
            !stages.iter().any(|stage| stage == "complete"),
            "a launch must not emit complete before Java is ready: {stages:?}"
        );
        state.control.finish(&task, Some("test"));

        // A standalone version install keeps its own complete event.
        let task = state.control.begin("install", "fixture", "Fixture").unwrap();
        install_with_effective_source_resolved_inner(
            &state,
            None,
            "fixture",
            &config,
            "official",
            &server.resolver(),
            true,
        )
        .await
        .unwrap();
        let stages = state.control.take_progress_stages();
        assert!(!stages.iter().any(|stage| stage == "java-check" || stage == "account-check"));
        let complete = stages
            .iter()
            .position(|stage| stage == "complete")
            .expect("a standalone install emits complete");
        assert!(
            stages.iter().position(|stage| stage == "download").unwrap() < complete,
            "{stages:?}"
        );
        state.control.finish(&task, None);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn c2_installs_refuse_while_a_game_from_the_same_root_runs() {
    let directory = source_test_directory("c2-install-root");
    let other = directory.join("other-root");
    fs::create_dir_all(&other).unwrap();
    let state = source_test_state(&directory);
    let config = state.snapshot().unwrap().config;
    let root = PathBuf::from(&config.game_directory);
    fs::create_dir_all(&root).unwrap();
    // An instance game from before this field existed has no library root.
    state.games.fixture_running_directory(&root.join("instances/a"), None);
    let before = require_install_root_stopped(&state, &config);
    #[cfg(windows)]
    let alias = PathBuf::from(root.to_string_lossy().to_uppercase());
    #[cfg(not(windows))]
    let alias = root.join(".");
    state.games.fixture_running_root(&alias);
    let during = require_install_root_stopped(&state, &config);
    let mut elsewhere = config.clone();
    elsewhere.game_directory = other.to_string_lossy().into_owned();
    let other_root = require_install_root_stopped(&state, &elsewhere);
    drop(state);
    fs::remove_dir_all(&directory).unwrap();
    assert!(before.is_ok(), "{before:?}");
    assert_eq!(during, Err(crate::errors::INSTALL_GAME_RUNNING.into()));
    assert!(other_root.is_ok(), "another root has its own libraries");
}

#[test]
fn c2_every_install_entry_checks_the_root_but_launch_does_not() {
    let source = crate::storage::executable_source(concat!(
        include_str!("../minecraft.rs"),
        include_str!("../game_launch.rs"),
    ));
    let body = |name: &str| {
        let (_, rest) = source.split_once(name).unwrap();
        rest.split_once("\n}").unwrap().0.to_owned()
    };
    let install = body("pub async fn install(\n");
    let checked = install.find("require_install_root_stopped(state, &config)?;").unwrap();
    assert!(checked < install.find("install_with_config(").unwrap());
    let launch = body("async fn launch_prepared(");
    assert!(!launch.contains("require_install_root_stopped"), "a second instance may still launch");
    let (_, record) = launch.split_once("let (game, child) = crate::processes::record_game(").unwrap();
    let (inputs, after) = record.split_once(").await").unwrap();
    assert!(inputs.contains("&game_dir, &root,"), "launch records its library root");
    assert!(after.contains("crate::processes::register(&app, &state, game, owner);"),
        "the registry uses the same game record");
    let loaders = crate::storage::executable_source(include_str!("../loaders.rs"));
    // Every loader install (interactive, retried, and the inner one other
    // installs call) goes through install_loader_resolving.
    let (_, inner) = loaders.split_once("pub async fn install_loader_inner(").unwrap();
    let (inner, _) = inner.split_once("\n}").unwrap();
    assert!(inner.contains("Box::pin(install_loader_resolving(state, app, loader, game_version, loader_version, &|_| {})).await"));
    let (_, loader) = loaders.split_once("async fn install_loader_resolving(").unwrap();
    let (loader, _) = loader.split_once("\n}").unwrap();
    let checked = loader.find("instance_guards::require_install_root_stopped(state, &state.snapshot()?.config)?;").unwrap();
    assert!(loader.find("resolved(&version);").unwrap() < checked, "the resolved version is recorded before anything is installed");
    assert!(checked < loader.find("minecraft::install(state, app, game_version)").unwrap());
    assert!(checked < loader.find("lightweight_loader(").unwrap());
}

fn manifest_fixture(mut versions: Vec<Value>) -> Vec<u8> {
    for version in &mut versions {
        if version.get("type").is_none() {
            version["type"] = json!("release");
        }
    }
    let latest = versions.first().and_then(|v| v["id"].as_str()).unwrap_or("source-test");
    serde_json::to_vec(&json!({
        "latest": {"release": latest, "snapshot": latest},
        "versions": versions,
    }))
    .unwrap()
}

#[test]
fn inherited_repair_respects_a_parked_parent() {
    block_on(async {
        let dir = source_test_directory("parked-parent");
        let state = source_test_state(&dir);
        let root = dir.join("game");
        let parent = root.join("versions/source-test");
        let loader = root.join("versions/loader-test");
        fs::create_dir_all(&loader).unwrap();
        fs::write(loader.join("loader-test.json"), br#"{"id":"loader-test","inheritsFrom":"source-test"}"#).unwrap();
        let profile = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let manifest = manifest_fixture(vec![json!({
            "id":"source-test", "url":"https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1":format!("{:x}", Sha1::digest(profile))
        })]);
        cache_manifest(&state, &manifest, false).await;
        cache_verified_profile(&state, "source-test", profile).await.unwrap();
        let folder = dir.join("instance-backups/base");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("restore-in-progress.json"), json!({
            "token":uuid::Uuid::new_v4(), "before":{"gameDirectory":parent},
            "after":{"gameDirectory":parent}, "selected":{"id":uuid::Uuid::new_v4(),"manifestSha256":"test"}
        }).to_string()).unwrap();
        let result = resolve_metadata_resolved(&state, "loader-test", &root, "official", &|_| panic!()).await;
        assert!(!parent.exists());
        assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
        drop(state);
        fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn damaged_official_profile_is_quarantined_and_refetched_through_its_inheriting_loader() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("damaged-vanilla-profile");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
        let damaged = &canonical[..canonical.len() - 6];
        let vanilla = root.join("versions/source-test/source-test.json");
        fs::create_dir_all(vanilla.parent().unwrap()).unwrap();
        fs::write(&vanilla, damaged).unwrap();
        let loader = root.join("versions/loader-test/loader-test.json");
        fs::create_dir_all(loader.parent().unwrap()).unwrap();
        let loader_bytes = br#"{"id":"loader-test","inheritsFrom":"source-test","mainClass":"net.fabricmc.loader.Main","libraries":[]}"#;
        fs::write(&loader, loader_bytes).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(canonical)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
        ]);
        let resolver = server.resolver();
        let result = resolve_metadata_resolved(&state, "loader-test", &root, "official", &resolver).await.unwrap();
        assert_eq!(result["id"], "loader-test");
        assert_eq!(result["_launcherClientId"], "source-test");
        assert_eq!(fs::read(&loader).unwrap(), loader_bytes);
        assert_eq!(fs::read(&vanilla).unwrap(), canonical);
        for _ in 0..2 {
            let backups: Vec<_> = fs::read_dir(vanilla.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path())
                .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("source-test.json.corrupt-"))
                .collect();
            assert_eq!(backups.len(), 1);
            assert_eq!(fs::read(backups[0].join("original.json")).unwrap(), damaged);
            assert!(resolve_metadata_resolved(&state, "loader-test", &root, "official", &resolver).await.is_ok());
        }
        assert_eq!(server.requests().len(), 2, "subsequent repairs use verified local bytes");
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn an_owned_profile_at_an_official_id_is_verified_not_trusted() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("owned-official-profile");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
        // What an earlier loader switch on the official folder wrote over
        // Mojang's profile, with its hash recorded as Voxelight's own.
        let rewritten = br#"{"id":"source-test","inheritsFrom":"source-test","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}"#;
        let official = root.join("versions/source-test/source-test.json");
        fs::create_dir_all(official.parent().unwrap()).unwrap();
        fs::write(&official, rewritten).unwrap();
        crate::instance_records::remember_owned_profile(&state, &official, rewritten).unwrap();
        let named = root.join("versions/Survival/Survival.json");
        fs::create_dir_all(named.parent().unwrap()).unwrap();
        let named_bytes = br#"{"id":"Survival","inheritsFrom":"source-test"}"#;
        fs::write(&named, named_bytes).unwrap();
        crate::instance_records::remember_owned_profile(&state, &named, named_bytes).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(canonical)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
        ]);
        let resolver = server.resolver();
        let result = resolve_metadata_resolved(&state, "Survival", &root, "official", &resolver).await.unwrap();
        assert_eq!(result["id"], "Survival");
        assert_eq!(result["mainClass"], "net.minecraft.client.main.Main", "the official metadata is used");
        assert_eq!(result["_launcherClientId"], "source-test");
        assert_eq!(result["arguments"]["game"], json!(["--demo"]));
        // A second resolve reads the now cached manifest, still without
        // trusting the recorded hash.
        let again = resolve_metadata_resolved(&state, "source-test", &root, "official", &resolver).await.unwrap();
        assert_eq!(again["mainClass"], "net.minecraft.client.main.Main");
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

fn assert_manifest_listed_damage_is_quarantined(damaged: &[u8]) {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("verification-damaged-profile");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let path = root.join("versions/source-test/source-test.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, damaged).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(canonical)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
        ]);
        let resolver = server.resolver();
        let result = official_metadata_with_resolver(&state, "source-test", &root, "official", &resolver).await;
        let installed = fs::read(&path).unwrap();
        let originals: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().filter_map(|entry| {
            let entry = entry.unwrap();
            entry.file_name().to_string_lossy().starts_with("source-test.json.corrupt-")
                .then(|| fs::read(entry.path().join("original.json")).unwrap())
        }).collect();
        let requests = server.requests().len();
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
        assert_eq!(result.unwrap()["id"], "source-test");
        assert_eq!(installed, canonical);
        assert_eq!(originals.as_slice(), [damaged]);
        assert_eq!(requests, 2);
    });
}

#[test]
fn h07_manifest_listed_empty_profile_is_quarantined() {
    assert_manifest_listed_damage_is_quarantined(b"");
}

#[test]
fn h07_manifest_listed_nul_filled_profile_is_quarantined() {
    assert_manifest_listed_damage_is_quarantined(&[0; 4096]);
}

#[test]
fn h07_manifest_listed_non_json_profile_is_quarantined() {
    assert_manifest_listed_damage_is_quarantined(b"unparseable bytes");
}

#[test]
fn h07_manifest_listed_short_truncated_profile_is_quarantined() {
    assert_manifest_listed_damage_is_quarantined(br#"{"id":"source-test","mainClass":"net"#);
}

#[test]
fn official_lookup_keeps_valid_custom_profiles_at_official_id() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("preserve-custom-profile");
        let root = directory.join("game");
        let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(canonical)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
        ]);
        let resolver = server.resolver();
        let path = root.join("versions/source-test/source-test.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let deep_valid = format!("{}0{}", "[".repeat(140), "]".repeat(140));
        for (index, custom) in [
            &br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"arguments":{"game":["--custom"]}}"#[..],
            &b"null"[..],
            &b"1e1024"[..],
            deep_valid.as_bytes(),
        ]
        .into_iter()
        .enumerate()
        {
            let state = source_test_state(&directory.join(format!("data-{index}")));
            fs::write(&path, custom).unwrap();
            let resolved = official_metadata_with_resolver(&state, "source-test", &root, "official", &resolver).await.unwrap();
            assert_eq!(resolved["arguments"]["game"], json!(["--demo"]));
            assert_eq!(fs::read(&path).unwrap(), custom);
            assert_eq!(crate::parts::file_count(path.parent().unwrap()), 1);
            assert_eq!(
                fs::read(verified_profile_path(&state.data_dir, "source-test").unwrap()).unwrap(),
                canonical
            );
        }
        drop(resolver);
        drop(server);
        fs::remove_dir_all(directory).unwrap();
    });
}

/// A version folder as PCL writes it: the vanilla version and the loader
/// merged into one profile under a free name, without `inheritsFrom`.
struct MergedFixture {
    directory: PathBuf,
    root: PathBuf,
    state: LauncherState,
    server: TestServer,
    official: Vec<u8>,
}

const MERGED_ID: &str = "1.20.4Fa";

fn merged_fixture(label: &str, change: impl FnOnce(&mut Value)) -> MergedFixture {
    let directory = source_test_directory(label);
    let root = directory.join("game");
    fs::create_dir_all(&root).unwrap();
    let state = LauncherState::test_fixture(
        directory.join("data"),
        Persisted {
            config: Config {
                game_directory: root.to_string_lossy().into_owned(),
                download_source: "official".into(),
                ..Config::default()
            },
            ..Persisted::default()
        },
        reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap(),
    );
    let client = b"official-1.20.4-client-jar";
    let library = |name: &str, host: &str| {
        let path = maven_path(name).unwrap();
        json!({ "name": name, "downloads": { "artifact": {
            "path": path, "url": format!("https://{host}/{path}"),
            "sha1": format!("{:x}", Sha1::digest(name.as_bytes())), "size": name.len(),
        }}})
    };
    let official = json!({
        "id": "1.20.4", "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },
        "downloads": { "client": {
            "url": "https://piston-data.mojang.com/v1/objects/client/1.20.4.jar",
            "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
        }},
        "libraries": [library("org.ow2.asm:asm:9.6", "libraries.minecraft.net")],
        "arguments": {
            "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
            "game": ["--username", "${auth_player_name}", "--version", "${version_name}"]
        }
    });
    let mut merged = official.clone();
    merged["id"] = json!(MERGED_ID);
    merged["clientVersion"] = json!("1.20.4");
    merged["mainClass"] = json!("net.fabricmc.loader.impl.launch.knot.KnotClient");
    // Not what Mojang publishes: the client must come from the official profile.
    merged["downloads"]["client"]["url"] = json!("https://piston-data.mojang.com/v1/objects/changed/client.jar");
    merged["downloads"]["client"]["sha1"] = json!("0".repeat(40));
    merged["libraries"] = json!([
        library("org.ow2.asm:asm:9.6", "libraries.minecraft.net"),
        library("org.ow2.asm:asm:9.10.1", "maven.fabricmc.net"),
        library("net.fabricmc:fabric-loader:0.19.3", "maven.fabricmc.net"),
        library("net.fabricmc:fabric-loader:0.19.3", "maven.fabricmc.net"),
    ]);
    change(&mut merged);
    let folder = root.join(format!("versions/{MERGED_ID}"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("{MERGED_ID}.json")), serde_json::to_vec_pretty(&merged).unwrap()).unwrap();
    fs::write(folder.join(format!("{MERGED_ID}.jar")), client).unwrap();
    for name in ["org.ow2.asm:asm:9.6", "org.ow2.asm:asm:9.10.1", "net.fabricmc:fabric-loader:0.19.3"] {
        let path = root.join("libraries").join(maven_path(name).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, name.as_bytes()).unwrap();
    }
    let official = serde_json::to_vec(&official).unwrap();
    let manifest = manifest_fixture(vec![json!({
        "id": "1.20.4", "type": "release",
        "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
        "sha1": format!("{:x}", Sha1::digest(&official)),
    })]);
    let server = TestServer::new(&[
        ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
        ("/piston-meta.mojang.com/v1/packages/1.20.4.json", 200, &official),
    ]);
    MergedFixture { directory, root, state, server, official }
}

impl MergedFixture {
    fn scan(&self) -> InstalledVersion {
        let mut found = scan_versions_with_data_dir(
            &self.state.snapshot().unwrap().config,
            Some(&self.state.data_dir),
        );
        assert_eq!(found.len(), 1, "no other version folder appears");
        found.remove(0)
    }

    async fn prepare(&self) -> Result<Value, String> {
        let config = self.state.snapshot().unwrap().config;
        install_with_effective_source_resolved(
            &self.state, None, MERGED_ID, &config, "official", &self.server.resolver(),
        )
        .await
        .map(|(_, metadata)| metadata)
    }

    fn finish(self) {
        let Self { directory, state, server, .. } = self;
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn a_merged_pcl_version_is_launchable_and_is_not_blocked() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = merged_fixture("merged-scan", |_| {});
        let scanned = fixture.scan();
        assert_eq!(scanned.reason, None);
        assert!(scanned.installed && scanned.launchable);
        assert_eq!(scanned.java_major, Some(17));
        crate::instance_scan::sync_version_instances(&fixture.state).unwrap();
        let instance = fixture.state.snapshot().unwrap().instances[0].clone();
        assert_eq!(instance.issue, None);
        assert_eq!(instance.loader, "fabric");
        let task = fixture.state.control.reserve_launch(MERGED_ID, Some(instance.id.clone())).unwrap();
        with_launch_preparation(&fixture.state, &task, MERGED_ID, Some(&instance.id), |_| async { Ok(()) })
            .await
            .unwrap();
        fixture.finish();
    });
}

#[test]
fn a_merged_pcl_version_prepares_once_with_the_official_client_and_its_own_loader() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = merged_fixture("merged-prepare", |_| {});
        let profile = fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.json"));
        let before = fs::read(&profile).unwrap();
        let metadata = fixture.prepare().await.unwrap();

        assert_eq!(metadata["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(metadata["_launcherBaseId"], "1.20.4");
        let official: Value = serde_json::from_slice(&fixture.official).unwrap();
        assert_eq!(metadata["downloads"], official["downloads"], "the client is the one Mojang publishes");
        assert_eq!(
            metadata["arguments"]["game"],
            json!(["--username", "${auth_player_name}", "--version", "${version_name}"]),
            "a merged profile already holds every argument once"
        );

        let classpath = build_classpath(&metadata, &fixture.root, MERGED_ID).unwrap();
        let names: Vec<_> = classpath.split(';').map(|path| path.rsplit('\\').next().unwrap()).collect();
        assert_eq!(names, ["asm-9.10.1.jar", "fabric-loader-0.19.3.jar", "1.20.4Fa.jar"]);

        // Another launcher's folder stays as it was: no extra vanilla
        // version beside it, and the profile itself is untouched.
        assert_eq!(fs::read(&profile).unwrap(), before);
        let versions: Vec<_> = fs::read_dir(fixture.root.join("versions")).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(versions, [MERGED_ID]);

        // The verified official profile is kept, so the next start needs no network.
        let requests = fixture.server.requests().len();
        fixture.prepare().await.unwrap();
        assert_eq!(fixture.server.requests().len(), requests);
        fixture.finish();
    });
}

#[test]
fn a_merged_version_names_the_minecraft_version_it_contains() {
    for (label, change) in [
        ("pcl", (|_: &mut Value| {}) as fn(&mut Value)),
        ("hmcl", |profile| {
            let object = profile.as_object_mut().unwrap();
            object.remove("clientVersion");
            object.insert("jar".into(), json!(MERGED_ID));
            object.insert("patches".into(), json!([
                { "id": "game", "version": "1.20.4" }, { "id": "fabric", "version": "0.19.3" }
            ]));
        }),
        ("forge", |profile| {
            profile.as_object_mut().unwrap().remove("clientVersion");
            profile["arguments"]["game"].as_array_mut().unwrap()
                .extend([json!("--fml.mcVersion"), json!("1.20.4")]);
        }),
        ("fabric", |profile| {
            profile.as_object_mut().unwrap().remove("clientVersion");
            profile["libraries"].as_array_mut().unwrap()
                .push(json!({ "name": "net.fabricmc:intermediary:1.20.4" }));
        }),
    ] {
        let fixture = merged_fixture(&format!("merged-names-{label}"), change);
        assert!(fixture.scan().launchable, "{label}");
        assert_eq!(
            crate::version_context::context_for_version(&fixture.root, MERGED_ID).unwrap(),
            ("1.20.4".to_owned(), Some("fabric".to_owned())),
            "{label}"
        );
        fixture.finish();
    }
}

#[test]
fn a_complete_version_without_a_recorded_version_is_named_by_its_client() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (label, main_class) in [
            ("loader", "net.fabricmc.loader.impl.launch.knot.KnotClient"),
            // A vanilla version that was only renamed.
            ("vanilla", "net.minecraft.client.main.Main"),
        ] {
            let fixture = merged_fixture(&format!("merged-client-{label}"), |profile| {
                profile.as_object_mut().unwrap().remove("clientVersion");
                profile["mainClass"] = json!(main_class);
            });
            let mut zip = zip::ZipWriter::new(
                fs::File::create(fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.jar"))).unwrap(),
            );
            zip.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, br#"{"id":"1.20.4","name":"1.20.4"}"#).unwrap();
            zip.finish().unwrap();
            assert!(fixture.scan().launchable, "{label}");
            assert_eq!(
                crate::version_context::context_for_version(&fixture.root, MERGED_ID).unwrap().0, "1.20.4",
                "{label}: content is matched with the version the client names"
            );
            // This JAR is not Mojang's, so the preparation goes on to fetch
            // the official client, which this test does not serve.
            assert!(fixture.prepare().await.is_err(), "{label}");
            assert!(
                fixture.server.requests().iter().any(|request| request.contains("objects/client/1.20.4.jar")),
                "{label}: {:?}", fixture.server.requests()
            );
            fixture.finish();
        }
    });
}

#[test]
fn a_merged_version_kept_only_as_patches_prepares() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = merged_fixture("merged-patches", |profile| {
            let mut game = profile.clone();
            let object = game.as_object_mut().unwrap();
            object.remove("clientVersion");
            object.insert("id".into(), json!("game"));
            object.insert("version".into(), json!("1.20.4"));
            *profile = json!({ "id": MERGED_ID, "jar": MERGED_ID, "root": true, "patches": [game] });
        });
        assert!(fixture.scan().launchable);
        assert_eq!(
            crate::version_context::context_for_version(&fixture.root, MERGED_ID).unwrap(),
            ("1.20.4".to_owned(), Some("fabric".to_owned()))
        );
        let metadata = fixture.prepare().await.unwrap();
        assert_eq!(metadata["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(metadata["_launcherBaseId"], "1.20.4");
        fixture.finish();
    });
}

#[test]
fn a_copied_complete_profile_uses_its_sources_verified_client() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(source_test_directory("copied-base")).unwrap();
        let state = Arc::new(source_test_state(holder.path()));
        let root = holder.path().join("game");
        let official = serde_json::to_vec(&json!({
            "id": "1.20.4", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
            "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                "sha1": format!("{:x}", Sha1::digest(b"official")) } }
        })).unwrap();
        fs::create_dir_all(root.join("versions/1.20.4")).unwrap();
        fs::write(root.join("versions/1.20.4/1.20.4.json"), &official).unwrap();
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
            "sha1": format!("{:x}", Sha1::digest(&official))
        })]), false).await;
        let folder = root.join("versions/Custom");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Custom.jar"), b"official").unwrap();
        fs::write(folder.join("Custom.json"), json!({
            "id": "Custom", "clientVersion": "1.20.4", "mainClass": "loader.Main",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }],
            "arguments": { "game": ["--username", "${auth_player_name}"] },
            "downloads": { "client": { "url": "https://example.invalid/stale.jar", "sha1": "0".repeat(40) } }
        }).to_string()).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Custom").unwrap();
        crate::instance_creation::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();
        let offline = |url: &str| panic!("unexpected request for {url}");
        let original = resolve_metadata_resolved(&state, "Custom", &root, "official", &offline).await.unwrap();
        let copy = resolve_metadata_resolved(&state, "Second", &root, "official", &offline).await.unwrap();
        assert_eq!(original["downloads"]["client"]["sha1"], format!("{:x}", Sha1::digest(b"official")));
        assert_eq!(copy["downloads"], original["downloads"]);
        assert_eq!(copy["_launcherBaseId"], "1.20.4");
    });
}

#[test]
fn a_copy_whose_minecraft_version_nobody_names_starts_as_it_was_written() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(source_test_directory("unnamed-copy")).unwrap();
        let state = Arc::new(source_test_state(holder.path()));
        let root = holder.path().join("game");
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json", "sha1": "0".repeat(40)
        })]), false).await;
        let folder = root.join("versions/Old");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Old.jar"), b"client").unwrap();
        fs::write(folder.join("Old.json"), json!({
            "id": "Old", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                "sha1": format!("{:x}", Sha1::digest(b"client")) } }
        }).to_string()).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Old").unwrap();
        crate::instance_creation::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();
        let offline = |url: &str| panic!("unexpected request for {url}");
        let copy = resolve_metadata_resolved(&state, "Second", &root, "official", &offline).await.unwrap();
        assert_eq!(copy["downloads"]["client"]["sha1"], format!("{:x}", Sha1::digest(b"client")));
    });
}

#[test]
fn a_rescan_keeps_an_unnamed_launcher_owned_copy_launchable() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(source_test_directory("unnamed-copy-rescan")).unwrap();
        let state = Arc::new(source_test_state(holder.path()));
        let root = holder.path().join("game");
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json", "sha1": "0".repeat(40)
        })]), false).await;
        let folder = root.join("versions/Old");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Old.jar"), b"client").unwrap();
        fs::write(folder.join("Old.json"), json!({
            "id": "Old", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                "sha1": format!("{:x}", Sha1::digest(b"client")) } }
        }).to_string()).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Old").unwrap();
        crate::instance_creation::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();

        crate::instance_scan::sync_version_instances(&state).unwrap();
        let copy = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Second").unwrap();
        assert_eq!(copy.issue, None, "a launcher-owned copy stays launchable after a rescan");
        let task = state.control.reserve_launch("Second", Some(copy.id.clone())).unwrap();
        let prepared = std::sync::atomic::AtomicBool::new(false);
        with_launch_preparation(&state, &task, "Second", Some(&copy.id), |_| async {
            prepared.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
        assert!(prepared.load(std::sync::atomic::Ordering::SeqCst));
    });
}

#[test]
fn a_merged_copy_that_names_no_client_download_uses_the_official_one() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = merged_fixture("merged-copy", |profile| {
            profile.as_object_mut().unwrap().remove("downloads");
        });
        // A copy Voxelight made itself: its hash is on record.
        let path = fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.json"));
        crate::instance_records::remember_owned_profile(&fixture.state, &path, &fs::read(&path).unwrap()).unwrap();
        let metadata = fixture.prepare().await.unwrap();
        let official: Value = serde_json::from_slice(&fixture.official).unwrap();
        assert_eq!(metadata["downloads"], official["downloads"]);
        fixture.finish();
    });
}

#[test]
fn a_merged_version_still_starts_offline_after_the_vanilla_version_beside_it_is_deleted() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut fixture = merged_fixture("merged-beside", |_| {});
        let vanilla = fixture.root.join("versions/1.20.4");
        fs::create_dir_all(&vanilla).unwrap();
        fs::write(vanilla.join("1.20.4.json"), &fixture.official).unwrap();
        fixture.prepare().await.unwrap();
        fs::remove_dir_all(&vanilla).unwrap();
        fixture.server = TestServer::new(&[]);
        fixture.prepare().await.unwrap();
        fixture.finish();
    });
}

const OFFLINE_BASE: &[u8] = br#"{"id":"1.20.4","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;

async fn offline_merged_base(state: &LauncherState, root: &Path) -> Value {
    let manifest = manifest_fixture(vec![json!({
        "id": "1.20.4",
        "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
        "sha1": format!("{:x}", Sha1::digest(OFFLINE_BASE)),
    })]);
    cache_manifest(state, &manifest, false).await;
    official_metadata_at_paths_with_prefetched(
        state, "1.20.4", &state.data_dir.join("verified-profiles"), Some(root),
        "official", &|url| panic!("unexpected request for {url}"), None, Some(MERGED_ID),
    ).await.unwrap()
}

#[test]
fn a_verified_sibling_refreshes_an_obsolete_merged_base_cache() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("merged-stale-cache");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let sibling = root.join("versions/1.20.4/1.20.4.json");
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(&sibling, OFFLINE_BASE).unwrap();
        let cache = verified_profile_path(&state.data_dir, "1.20.4").unwrap();
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(&cache, br#"{"id":"1.20.4","mainClass":"net.minecraft.client.main.Main","type":"release"}"#).unwrap();

        offline_merged_base(&state, &root).await;
        assert_eq!(fs::read(&cache).unwrap(), OFFLINE_BASE);
        fs::remove_file(sibling).unwrap();
        assert_eq!(offline_merged_base(&state, &root).await["id"], "1.20.4");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn a_cached_merged_base_survives_an_oversized_sibling() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("merged-oversized-sibling");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        cache_verified_profile(&state, "1.20.4", OFFLINE_BASE).await.unwrap();
        let sibling = root.join("versions/1.20.4/1.20.4.json");
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::File::create(&sibling).unwrap().set_len(VERSION_PROFILE_BYTES + 1).unwrap();

        assert_eq!(offline_merged_base(&state, &root).await["id"], "1.20.4");
        assert_eq!(fs::metadata(sibling).unwrap().len(), VERSION_PROFILE_BYTES + 1);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn a_library_nobody_publishes_a_checksum_for_is_used_as_installed() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let jar = || {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            zip.start_file("a.class", zip::write::SimpleFileOptions::default()).unwrap();
            zip.finish().unwrap().into_inner()
        };
        for (label, library, name) in [
            // Made on this PC by the OptiFine installer.
            ("optifine", json!({ "name": "optifine:OptiFine:1.20.4_HD_U_I7" }), "optifine:OptiFine:1.20.4_HD_U_I7"),
            // The publisher has no .sha1 file for it.
            ("no-sidecar", json!({ "name": "net.minecraftforge:forge:1.7.10-10", "url": "https://maven.minecraftforge.net/" }), "net.minecraftforge:forge:1.7.10-10"),
            // A host this launcher downloads nothing from.
            ("host", json!({ "name": "com.mumfrey:liteloader:1.12.2", "url": "https://dl.liteloader.com/versions/" }), "com.mumfrey:liteloader:1.12.2"),
            ("host-sha1", json!({ "name": "net.labymod:LabyMod:4", "downloads": { "artifact": {
                "path": "net/labymod/LabyMod/4/LabyMod-4.jar", "url": "https://releases.r2.labymod.net/LabyMod-4.jar",
                "sha1": format!("{:x}", Sha1::digest(jar())), "size": jar().len(),
            }}}), "net.labymod:LabyMod:4"),
        ] {
            let fixture = merged_fixture(&format!("merged-local-{label}"), |profile| {
                profile["libraries"].as_array_mut().unwrap().push(library);
            });
            let path = fixture.root.join("libraries").join(maven_path(name).unwrap());
            assert!(fixture.prepare().await.is_err(), "{label}: a missing file is still an error");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"cut off").unwrap();
            assert!(fixture.prepare().await.is_err(), "{label}: a damaged file is not used");
            fs::write(&path, jar()).unwrap();
            let metadata = fixture.prepare().await.unwrap_or_else(|error| panic!("{label}: {error}"));
            let file = path.file_name().unwrap().to_str().unwrap().to_owned();
            assert!(build_classpath(&metadata, &fixture.root, MERGED_ID).unwrap().contains(&file), "{label}");
            assert_eq!(fs::read(&path).unwrap(), jar(), "{label}");
            if label == "optifine" {
                assert!(!fixture.server.requests().iter().any(|request| request.contains("optifine")), "nobody is asked");
            }
            fixture.finish();
        }
    });
}

#[test]
fn a_merged_version_started_offline_for_the_first_time_asks_for_a_connection_by_its_own_name() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut fixture = merged_fixture("merged-offline", |_| {});
        fixture.server = TestServer::new(&[]);
        let error = fixture.prepare().await.unwrap_err();
        assert_eq!(error, format!("{}{MERGED_ID}", crate::errors::PROFILE_OFFLINE_UNVERIFIED_PREFIX));
        fixture.finish();
    });
}

#[test]
fn a_merged_version_without_a_known_minecraft_version_stays_blocked() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (label, base) in [("none", None), ("invalid", Some("../1.20.4")), ("unlisted", Some("1.99"))] {
            let fixture = merged_fixture(&format!("merged-unknown-{label}"), |profile| {
                profile.as_object_mut().unwrap().remove("clientVersion");
                if let Some(base) = base {
                    profile["clientVersion"] = json!(base);
                }
            });
            if base != Some("1.99") {
                assert_eq!(fixture.scan().reason_code.as_deref(), Some("metadataInvalid"), "{label}");
            }
            assert!(fixture.prepare().await.is_err(), "{label}");
            fixture.finish();
        }
    });
}

#[test]
fn fb_launch_other_launcher_vanilla_profile_prepares_using_verified_metadata_and_preserves_local_file() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-launch-vanilla");
        let data_dir = directory.join("data");
        let root = directory.join("game");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            data_dir.clone(),
            Persisted {
                config: Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    download_source: "official".into(),
                    ..Config::default()
                },
                ..Persisted::default()
            },
            reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
        );
        let client_bytes = b"official-1.21.1-client-jar";
        let lib_bytes = b"official-library-jar";
        let asset_bytes = b"official-asset-bytes";
        let log_bytes = b"official-log-config";
        let asset_hash = format!("{:x}", Sha1::digest(asset_bytes));
        let asset_prefix = &asset_hash[..2];
        let asset_index_bytes = serde_json::to_vec(&json!({
            "objects": {
                "minecraft/sounds/click.ogg": {
                    "hash": asset_hash,
                    "size": asset_bytes.len(),
                }
            }
        }))
        .unwrap();
        let official_value = json!({
            "id": "1.21.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
            "downloads": {
                "client": {
                    "url": "https://piston-data.mojang.com/v1/objects/client/1.21.1.jar",
                    "sha1": format!("{:x}", Sha1::digest(client_bytes)),
                    "size": client_bytes.len(),
                }
            },
            "libraries": [{
                "name": "com.example:official-lib:1.0",
                "downloads": {
                    "artifact": {
                        "path": "com/example/official-lib/1.0/official-lib-1.0.jar",
                        "url": "https://libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar",
                        "sha1": format!("{:x}", Sha1::digest(lib_bytes)),
                        "size": lib_bytes.len(),
                    }
                }
            }],
            "assetIndex": {
                "id": "17",
                "url": "https://piston-meta.mojang.com/v1/packages/assets/17.json",
                "sha1": format!("{:x}", Sha1::digest(&asset_index_bytes)),
                "size": asset_index_bytes.len(),
            },
            "logging": {
                "client": {
                    "argument": "-Dlog4j.configurationFile=${path}",
                    "file": {
                        "id": "client-1.12.xml",
                        "url": "https://piston-data.mojang.com/v1/objects/log/client-1.12.xml",
                        "sha1": format!("{:x}", Sha1::digest(log_bytes)),
                        "size": log_bytes.len(),
                    },
                    "type": "log4j2-xml",
                }
            },
            "arguments": {
                "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
                "game": ["--username", "${auth_player_name}", "--version", "${version_name}"]
            }
        });
        let official_bytes = serde_json::to_vec(&official_value).unwrap();

        // A parent profile that must never be followed from the tampered
        // vanilla file. It exists so a resolver that trusts the local
        // inheritsFrom would visibly merge it into the launch.
        let parent_client_bytes = b"official-1.21-client-jar";
        let parent_value = json!({
            "id": "1.21",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
            "downloads": {
                "client": {
                    "url": "https://piston-data.mojang.com/v1/objects/client/1.21.jar",
                    "sha1": format!("{:x}", Sha1::digest(parent_client_bytes)),
                    "size": parent_client_bytes.len(),
                }
            },
            "libraries": [],
            "arguments": {
                "jvm": ["-cp", "${classpath}"],
                "game": ["--username", "${auth_player_name}"]
            }
        });
        let parent_bytes = serde_json::to_vec(&parent_value).unwrap();

        // Other launcher wrote a reformatted version JSON that also adds
        // inheritsFrom/jar, an extra field, an extra JVM argument, an
        // injected library, and altered mainClass/Java/type/logging fields.
        let mut local_value = official_value.clone();
        local_value["inheritsFrom"] = json!("1.21");
        local_value["jar"] = json!("1.21");
        local_value["_otherLauncher"] = json!("pcl2");
        local_value["type"] = json!("custom");
        local_value["javaVersion"]["majorVersion"] = json!(8);
        local_value["mainClass"] = json!("com.example.TamperedMain");
        local_value["arguments"]["jvm"]
            .as_array_mut()
            .unwrap()
            .push(json!("-Dlocal.unverified.arg=should-not-be-used"));
        local_value["libraries"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "com.untrusted:injected:1.0"}));
        local_value["logging"]["client"]["file"]["id"] = json!("client-tampered.xml");
        local_value["logging"]["client"]["file"]["url"] =
            json!("https://piston-data.mojang.com/v1/objects/tampered/client-tampered.xml");
        local_value["logging"]["client"]["file"]["sha1"] =
            json!(format!("{:x}", Sha1::digest(b"tampered-log")));
        local_value["logging"]["client"]["file"]["size"] = json!(12);
        let local_bytes = serde_json::to_vec_pretty(&local_value).unwrap();
        let local_json = root.join("versions/1.21.1/1.21.1.json");
        fs::create_dir_all(local_json.parent().unwrap()).unwrap();
        fs::write(&local_json, &local_bytes).unwrap();

        let manifest = manifest_fixture(vec![
            json!({
                "id": "1.21.1",
                "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": format!("{:x}", Sha1::digest(&official_bytes)),
            }),
            json!({
                "id": "1.21",
                "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.json",
                "sha1": format!("{:x}", Sha1::digest(&parent_bytes)),
            }),
        ]);
        let asset_route = format!("/resources.download.minecraft.net/{asset_prefix}/{asset_hash}");
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/1.21.1.json", 200, &official_bytes),
            ("/piston-meta.mojang.com/v1/packages/1.21.json", 200, &parent_bytes),
            ("/piston-data.mojang.com/v1/objects/client/1.21.1.jar", 200, client_bytes),
            ("/piston-data.mojang.com/v1/objects/client/1.21.jar", 200, parent_client_bytes),
            ("/piston-data.mojang.com/v1/objects/log/client-1.12.xml", 200, log_bytes),
            ("/piston-data.mojang.com/v1/objects/tampered/client-tampered.xml", 200, b"tampered-log"),
            ("/libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar", 200, lib_bytes),
            ("/piston-meta.mojang.com/v1/packages/assets/17.json", 200, &asset_index_bytes),
            (&asset_route, 200, asset_bytes),
        ]);
        let resolver = server.resolver();

        // Exercise the production install path that launch_prepared calls,
        // rather than reimplementing its download pipeline in the test.
        let config = state.snapshot().unwrap().config;
        let (installed, metadata) = install_with_effective_source_resolved(
            &state,
            None,
            "1.21.1",
            &config,
            "official",
            &resolver,
        )
        .await
        .unwrap();
        assert_eq!(installed.version_id, "1.21.1");
        assert_eq!(metadata["mainClass"], "net.minecraft.client.main.Main");
        assert_eq!(metadata["javaVersion"]["majorVersion"], 21);
        assert_eq!(metadata["logging"]["client"]["file"]["id"], "client-1.12.xml");
        assert_eq!(metadata["libraries"].as_array().unwrap().len(), 1);
        assert!(!metadata["libraries"].as_array().unwrap().iter().any(|library| {
            library["name"].as_str().is_some_and(|name| name.contains("injected"))
        }));

        let classpath = build_classpath(&metadata, &root, "1.21.1").unwrap();
        assert!(classpath.contains("official-lib-1.0.jar"));
        assert!(classpath.contains("1.21.1.jar"));
        assert!(!classpath.contains("injected"));
        let natives = root.join("natives");
        let variables = HashMap::from([
            ("auth_player_name".into(), "Tester".into()),
            ("version_name".into(), "1.21.1".into()),
            ("natives_directory".into(), process_path_text(&natives).unwrap()),
            ("classpath".into(), classpath.clone()),
        ]);
        let mut arguments = vec!["-Xmx2048M".to_owned()];
        // The production launch-argument builder, fed the metadata the
        // production install returned: this is the closest testable point
        // to what launch_prepared hands to Java.
        let logging = logging_argument(&state, &root, Some("official"), &metadata, &resolver).await.unwrap();
        let jvm_count = append_version_launch_arguments(
            &config,
            logging,
            &metadata,
            &variables,
            &natives,
            &classpath,
            None,
            None,
            &mut arguments,
        ).unwrap();
        assert_eq!(arguments[jvm_count], "net.minecraft.client.main.Main");
        assert!(
            !arguments.iter().any(|arg| arg.contains("local.unverified.arg")),
            "extra JVM arg in the tampered local file must never reach the launch: {arguments:?}"
        );
        assert!(
            !arguments.iter().any(|arg| arg.contains("Tampered") || arg.contains("tampered")),
            "tampered mainClass or logging config must never reach the launch: {arguments:?}"
        );
        assert!(
            arguments.iter().any(|arg| arg.contains("client-1.12.xml")),
            "the verified logging config must reach the launch: {arguments:?}"
        );
        assert_eq!(java_constraint(&metadata, None).required, 21);

        assert_eq!(
            fs::read(&local_json).unwrap(),
            local_bytes,
            "unverified local file bytes in .minecraft must remain untouched"
        );
        let mut version_entries: Vec<_> = fs::read_dir(local_json.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        version_entries.sort();
        assert_eq!(version_entries, ["1.21.1.jar", "1.21.1.json"]);

        let verified_copy = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
        assert_eq!(fs::read(&verified_copy).unwrap(), official_bytes);
        assert_eq!(
            verified_profile_bytes(&state, &root, "1.21.1").await.unwrap(),
            official_bytes,
            "installer staging receives the exact verified bytes, not a path to re-read"
        );
        assert_eq!(fs::read(&local_json).unwrap(), local_bytes);
        let requests = server.requests();
        assert!(
            requests.iter().any(|request| request.contains("client-1.12.xml")),
            "the verified logging config is downloaded: {requests:?}"
        );
        assert!(
            !requests.iter().any(|request| request.contains("tampered")),
            "the tampered logging config is never requested: {requests:?}"
        );
        assert!(
            !requests.iter().any(|request| request.contains("packages/1.21.json")),
            "a manifest-listed vanilla id must be terminal: {requests:?}"
        );
        assert!(
            !requests.iter().any(|request| request.contains("client/1.21.jar")),
            "the parent profile is never downloaded: {requests:?}"
        );

        // Library scan picks up Voxelight's verified copy (Java 21, release), not local custom/8.
        let scanned =
            scan_versions_with_data_dir(&state.snapshot().unwrap().config, Some(&state.data_dir));
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].id, "1.21.1");
        assert!(scanned[0].installed && scanned[0].launchable);
        assert_eq!(scanned[0].version_type, "release");
        assert_eq!(scanned[0].java_major, Some(21));

        // Subsequent launch works offline using the launcher-owned verified copy.
        let address = server.address.clone();
        drop(resolver);
        drop(server);
        let offline = |url: &str| TestServer::resolve(&address, url);
        let offline_metadata =
            resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
                .await
                .unwrap();
        assert_eq!(offline_metadata["javaVersion"]["majorVersion"], 21);
        assert!(!offline_metadata["arguments"]["jvm"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg.as_str().is_some_and(|s| s.contains("local.unverified.arg"))));
        assert_eq!(fs::read(&local_json).unwrap(), local_bytes);

        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_launch_fabric_child_inheriting_other_launcher_vanilla_profile_prepares_cleanly() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-launch-fabric-child");
        let data_dir = directory.join("data");
        let root = directory.join("game");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            data_dir,
            Persisted {
                config: Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    download_source: "official".into(),
                    ..Config::default()
                },
                ..Persisted::default()
            },
            reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
        );
        let client_bytes = b"official-1.21.1-client-jar";
        let official_lib = b"official-asm-jar";
        let fabric_lib = b"fabric-loader-0.19.3-jar";
        let official_value = json!({
            "id": "1.21.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
            "downloads": {
                "client": {
                    "url": "https://piston-data.mojang.com/v1/objects/client/1.21.1.jar",
                    "sha1": format!("{:x}", Sha1::digest(client_bytes)),
                    "size": client_bytes.len(),
                }
            },
            "libraries": [{
                "name": "com.example:official-lib:1.0",
                "downloads": {
                    "artifact": {
                        "path": "com/example/official-lib/1.0/official-lib-1.0.jar",
                        "url": "https://libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar",
                        "sha1": format!("{:x}", Sha1::digest(official_lib)),
                        "size": official_lib.len(),
                    }
                }
            }],
            "arguments": {
                "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
                "game": ["--username", "${auth_player_name}"]
            }
        });
        let official_bytes = serde_json::to_vec(&official_value).unwrap();

        let mut local_vanilla = official_value.clone();
        local_vanilla["_otherLauncher"] = json!("hmcl");
        local_vanilla["javaVersion"]["majorVersion"] = json!(8);
        local_vanilla["arguments"]["jvm"]
            .as_array_mut()
            .unwrap()
            .push(json!("-Dlocal.unverified.arg=should-not-be-used"));
        let local_vanilla_bytes = serde_json::to_vec_pretty(&local_vanilla).unwrap();
        let vanilla_path = root.join("versions/1.21.1/1.21.1.json");
        fs::create_dir_all(vanilla_path.parent().unwrap()).unwrap();
        fs::write(&vanilla_path, &local_vanilla_bytes).unwrap();

        let fabric_value = json!({
            "id": "1.21.1-fabric-0.19.3",
            "inheritsFrom": "1.21.1",
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "arguments": {
                "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "],
                "game": []
            },
            "libraries": [{
                "name": "net.fabricmc:fabric-loader:0.19.3",
                "url": "https://maven.fabricmc.net/",
                "sha1": format!("{:x}", Sha1::digest(fabric_lib)),
                "size": fabric_lib.len(),
            }]
        });
        let fabric_bytes = serde_json::to_vec_pretty(&fabric_value).unwrap();
        let fabric_path =
            root.join("versions/1.21.1-fabric-0.19.3/1.21.1-fabric-0.19.3.json");
        fs::create_dir_all(fabric_path.parent().unwrap()).unwrap();
        fs::write(&fabric_path, &fabric_bytes).unwrap();

        let manifest = manifest_fixture(vec![json!({
            "id": "1.21.1",
            "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
            "sha1": format!("{:x}", Sha1::digest(&official_bytes)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/1.21.1.json", 200, &official_bytes),
            ("/piston-data.mojang.com/v1/objects/client/1.21.1.jar", 200, client_bytes),
            ("/libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar", 200, official_lib),
            ("/maven.fabricmc.net/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar", 200, fabric_lib),
        ]);
        let resolver = server.resolver();

        let task = state
            .control
            .reserve_launch("1.21.1-fabric-0.19.3", None)
            .unwrap();
        let shared = &state;
        let (metadata, classpath, jvm_args) = with_launch_preparation(
            &state,
            &task,
            "1.21.1-fabric-0.19.3",
            None,
            |snapshot| async move {
                let root = Path::new(&snapshot.config.game_directory);
                let metadata = resolve_metadata_resolved(
                    shared,
                    "1.21.1-fabric-0.19.3",
                    root,
                    "official",
                    &resolver,
                )
                .await?;
                let client_id = metadata["_launcherClientId"].as_str().unwrap().to_owned();
                let client = download_from(
                    &metadata["downloads"]["client"],
                    root,
                    Some(&format!("versions/{client_id}/{client_id}.jar")),
                )?;
                ensure_download_with_source_and_control_resolved(
                    shared.client()?,
                    Ok(None),
                    &client,
                    "official",
                    Some(&shared.control),
                    &resolver,
                )
                .await?;
                let libraries_root = safe_join(root, "libraries")?;
                for library in metadata["libraries"].as_array().unwrap() {
                    if let Some(download) =
                        library_download_with_source(shared, library, &libraries_root, "official")
                            .await?
                    {
                        ensure_download_with_source_and_control_resolved(
                            shared.client()?,
                            Ok(None),
                            &download,
                            "official",
                            Some(&shared.control),
                            &resolver,
                        )
                        .await?;
                    }
                }
                let classpath = build_classpath(&metadata, root, "1.21.1-fabric-0.19.3")?;
                let natives = root.join("natives");
                let variables = HashMap::from([
                    ("natives_directory".into(), process_path_text(&natives)?),
                    ("classpath".into(), classpath.clone()),
                ]);
                let jvm_args =
                    metadata_jvm_arguments(&metadata, &variables, &natives, &classpath)?;
                Ok((metadata, classpath, jvm_args))
            },
        )
        .await
        .unwrap();

        assert_eq!(metadata["id"], "1.21.1-fabric-0.19.3");
        assert_eq!(metadata["_launcherBaseId"], "1.21.1");
        assert_eq!(
            metadata["mainClass"],
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );
        assert_eq!(java_constraint(&metadata, Some("fabric")).required, 21);
        assert!(classpath.contains("fabric-loader-0.19.3.jar"));
        assert!(classpath.contains("official-lib-1.0.jar"));
        assert!(classpath.contains("1.21.1.jar"));
        assert!(jvm_args
            .iter()
            .any(|arg| arg == "-DFabricMcEmu= net.minecraft.client.main.Main "));
        assert!(!jvm_args
            .iter()
            .any(|arg| arg.contains("local.unverified.arg")));
        assert_eq!(fs::read(&vanilla_path).unwrap(), local_vanilla_bytes);
        assert_eq!(fs::read(&fabric_path).unwrap(), fabric_bytes);

        let scanned =
            scan_versions_with_data_dir(&state.snapshot().unwrap().config, Some(&state.data_dir));
        let fabric_entry = scanned
            .iter()
            .find(|item| item.id == "1.21.1-fabric-0.19.3")
            .unwrap();
        assert!(fabric_entry.installed && fabric_entry.launchable);
        assert_eq!(fabric_entry.java_major, Some(21));

        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_review_tampered_verified_cache_is_ignored() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-review-tampered-cache");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let official = br#"{"id":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":21},"libraries":[]}"#;
        // A syntactically valid profile planted in the launcher-owned cache
        // whose SHA-1 is not in any allowed manifest.
        let tampered = br#"{"id":"1.21.1","type":"snapshot","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":17},"libraries":[],"arguments":{"jvm":["-Dcached.tampered=1"]}}"#;
        let local_bytes = br#"{"id":"1.21.1","type":"custom","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":8},"libraries":[]}"#;
        let local_path = root.join("versions/1.21.1/1.21.1.json");
        fs::create_dir_all(local_path.parent().unwrap()).unwrap();
        fs::write(&local_path, local_bytes).unwrap();
        fs::write(local_path.with_extension("jar"), b"client").unwrap();
        let cache = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(&cache, tampered).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "1.21.1",
            "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
            "sha1": format!("{:x}", Sha1::digest(official)),
        })]);
        cache_manifest(&state, &manifest, false).await;

        let config = Config {
            game_directory: root.to_string_lossy().into_owned(),
            download_source: "official".into(),
            ..Config::default()
        };
        let scanned = scan_versions_with_data_dir(&config, Some(&state.data_dir));
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].version_type, "custom", "the tampered cache is not a trusted profile");
        assert_eq!(scanned[0].java_major, Some(8), "the local profile is still the only readable one");

        // The production scan path (recorded active data directory) must
        // ignore the same tampered copy.
        record_active_data_dir(&state.data_dir);
        let scanned = scan_versions(&config);
        clear_test_active_data_dir();
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].version_type, "custom");

        // The installer staging helper also refuses the tampered cache and
        // never falls back to copying the unverified .minecraft JSON.
        let staged = directory.join("stage/versions/1.21.1/1.21.1.json");
        assert!(crate::loader_installer::stage_verified_base_profile(&state, &root, "1.21.1", &staged)
            .await
            .is_err());
        assert!(!staged.exists());

        assert_eq!(fs::read(&local_path).unwrap(), local_bytes);
        assert_eq!(fs::read(&cache).unwrap(), tampered);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_review_scan_verifies_cached_profiles_only_against_the_configured_source() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-review-scan-source");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let local_value = json!({
            "id": "1.21.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": 8 },
            "libraries": []
        });
        let local_path = root.join("versions/1.21.1/1.21.1.json");
        fs::create_dir_all(local_path.parent().unwrap()).unwrap();
        fs::write(&local_path, serde_json::to_vec_pretty(&local_value).unwrap()).unwrap();
        fs::write(local_path.with_extension("jar"), b"client").unwrap();

        // A profile verified only by the mirror's manifest.
        let mirror_value = json!({
            "id": "1.21.1",
            "type": "snapshot",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": 17 },
            "libraries": [],
            "_mirror": "bmclapi"
        });
        let mirror_bytes = serde_json::to_vec(&mirror_value).unwrap();
        let mirror_manifest = manifest_fixture(vec![
            json!({
                "id": "1.21", "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.json",
                "sha1": "a".repeat(40),
            }),
            json!({
                "id": "1.21.1", "type": "snapshot",
                "url": "https://piston-meta.mojang.com/v1/packages/mirror-1.21.1.json",
                "sha1": format!("{:x}", Sha1::digest(&mirror_bytes)),
            }),
        ]);
        cache_manifest(&state, &mirror_manifest, true).await;
        let cache = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(&cache, &mirror_bytes).unwrap();

        let official_config = Config {
            game_directory: root.to_string_lossy().into_owned(),
            download_source: "official".into(),
            ..Config::default()
        };
        let scanned = scan_versions_with_data_dir(&official_config, Some(&state.data_dir));
        assert_eq!(scanned.len(), 1);
        assert_eq!(
            scanned[0].version_type, "release",
            "a profile verified only against the mirror must be ignored for the official source"
        );
        assert_eq!(scanned[0].java_major, Some(8));

        // The production scan_versions data-dir path behaves the same.
        record_active_data_dir(&state.data_dir);
        let scanned = scan_versions(&official_config);
        clear_test_active_data_dir();
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].version_type, "release");
        assert_eq!(scanned[0].java_major, Some(8));

        // Sanity check: the same cached copy is trusted when the mirror is
        // the configured source, so the assertion above is about the source.
        let mirror_config = Config {
            download_source: "bmclapi".into(),
            ..official_config
        };
        let scanned = scan_versions_with_data_dir(&mirror_config, Some(&state.data_dir));
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].version_type, "snapshot");
        assert_eq!(scanned[0].java_major, Some(17));

        assert_eq!(fs::read(&local_path).unwrap(), serde_json::to_vec_pretty(&local_value).unwrap());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn base_client_uses_the_verified_private_copy_and_repairs_owned_files() {
    block_on(async {
        let directory = source_test_directory("base-client");
        let state = source_test_state(&directory);
        let config = state.snapshot().unwrap().config;
        let root = Path::new(&config.game_directory);
        let public = root.join("versions/source-test/source-test.jar");
        let private = root.join("versions/source-test/.voxelight-client/source-test.jar");
        fs::create_dir_all(private.parent().unwrap()).unwrap();
        let child = root.join("versions/Pack");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"source-test"}"#).unwrap();
        let client = b"verified";
        let profile = serde_json::to_vec(&json!({
            "id":"source-test", "mainClass":"net.minecraft.client.main.Main", "libraries":[],
            "downloads":{"client":{"url":"", "size":client.len(),
                "sha1":format!("{:x}", Sha1::digest(client))}}
        })).unwrap();
        fs::write(public.with_extension("json"), &profile).unwrap();
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id":"source-test", "url":"https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1":format!("{:x}", Sha1::digest(&profile)),
        })]), false).await;
        let prepare = |id: &'static str| install_with_effective_source_resolved(
            &state, None, id, &config, "official", &|url| panic!("unexpected request for {url}"),
        );
        fs::write(&public, b"modified").unwrap();
        fs::write(&private, client).unwrap();
        let (_, pack) = prepare("Pack").await.unwrap();
        assert_eq!(fs::read(&public).unwrap(), b"modified");
        assert_eq!(fs::read(build_classpath(&pack, root, "Pack").unwrap()).unwrap(), client);
        #[cfg(windows)]
        {
            fs::rename(&child, child.with_file_name("pack")).unwrap();
            if child.exists() {
                let (_, renamed) = prepare("pack").await.unwrap();
                assert_eq!(fs::read(build_classpath(&renamed, root, "pack").unwrap()).unwrap(), client);
                let manifest = manifest_fixture(vec![
                    json!({"id":"source-test", "url":"https://piston-meta.mojang.com/base.json",
                        "sha1":format!("{:x}", Sha1::digest(&profile))}),
                    json!({"id":"Pack", "url":"https://piston-meta.mojang.com/pack.json", "sha1":"a".repeat(40)}),
                ]);
                cache_manifest(&state, &manifest, false).await;
                assert!(resolve_local_chain(root, "pack", None, &[parse_manifest(&manifest).unwrap()]).is_err());
                assert!(prepare("pack").await.is_err());
            }
        }
        let (_, direct) = prepare("source-test").await.unwrap();
        assert_eq!(PathBuf::from(build_classpath(&direct, root, "source-test").unwrap()), private);
        assert_eq!(fs::read(&public).unwrap(), b"modified");

        fs::remove_file(&public).unwrap();
        let (_, direct) = prepare("source-test").await.unwrap();
        assert_eq!(PathBuf::from(build_classpath(&direct, root, "source-test").unwrap()), public);
        assert_eq!(fs::read(&public).unwrap(), client);
        fs::write(&public, b"old").unwrap();
        state.update(|data| {
            data.owned_profiles.insert(crate::loader_switch::owned_profile_key(&public), crate::storage::sha256(&public)?);
            Ok(())
        }).unwrap();
        prepare("source-test").await.unwrap();
        assert_eq!(fs::read(&public).unwrap(), client);
        fs::write(&public, b"edited").unwrap();
        prepare("source-test").await.unwrap();
        assert_eq!(fs::read(&public).unwrap(), b"edited");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn a_fully_cached_install_is_verified_without_a_usable_network_client() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("offline-client");
        let mut state = source_test_state(&directory);
        // A saved proxy credential could not be read at startup.
        state.fail_client("proxy.connection");
        assert_eq!(manifest_with_resolver(&state, "official", &identity_url).await.unwrap_err(), "proxy.connection");
        let config = state.snapshot().unwrap().config;
        let root = PathBuf::from(&config.game_directory);
        let sha1 = |bytes: &[u8]| format!("{:x}", Sha1::digest(bytes));
        let (client, library, asset) = (b"client".as_slice(), b"library".as_slice(), b"asset".as_slice());
        let index = serde_json::to_vec(&json!({
            "objects": {"fixture.txt": {"hash": sha1(asset), "size": asset.len()}}
        })).unwrap();
        let profile = serde_json::to_vec(&json!({
            "id": "source-test", "mainClass": "net.minecraft.client.main.Main",
            "libraries": [{"name": "org.example:demo:1", "downloads": {"artifact": {
                "path": "org/example/demo/1/demo-1.jar",
                "url": "https://libraries.minecraft.net/org/example/demo/1/demo-1.jar",
                "sha1": sha1(library), "size": library.len(),
            }}}],
            "assetIndex": {"id": "fixture", "sha1": sha1(&index), "size": index.len(),
                "url": "https://piston-meta.mojang.com/v1/packages/fixture/fixture.json"},
            "downloads": {"client": {"sha1": sha1(client), "size": client.len(),
                "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar"}},
        })).unwrap();
        let asset_path = root.join(format!("assets/objects/{}/{}", &sha1(asset)[..2], sha1(asset)));
        for (path, bytes) in [
            (root.join("versions/source-test/source-test.json"), profile.as_slice()),
            (root.join("versions/source-test/source-test.jar"), client),
            (root.join("libraries/org/example/demo/1/demo-1.jar"), library),
            (root.join("assets/indexes/fixture.json"), index.as_slice()),
            (asset_path.clone(), asset),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": sha1(&profile),
        })]), false).await;
        let install = || install_with_effective_source_resolved(
            &state, None, "source-test", &config, "official", &|url| panic!("unexpected request for {url}"),
        );
        let (installed, _) = install().await.unwrap();
        assert_eq!((installed.downloaded, installed.reused), (0, 3));
        // The version list also falls back to its cache.
        assert!(manifest_with_resolver(&state, "official", &identity_url).await.is_ok());
        // A file that has to be fetched still reports why the client is missing.
        fs::remove_file(&asset_path).unwrap();
        assert_eq!(install().await.unwrap_err(), "proxy.connection");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn inherited_client_alias_preserves_unowned_and_modified_jars() {
    async fn prepare(state: &LauncherState, client: &[u8]) -> String {
        let config = state.snapshot().unwrap().config;
        let root = Path::new(&config.game_directory);
        let base = root.join("versions/source-test");
        fs::create_dir_all(&base).unwrap();
        let metadata = serde_json::to_vec(&json!({
            "id": "source-test", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
            "downloads": {"client": {
                "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
                "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
            }}
        })).unwrap();
        fs::write(base.join("source-test.json"), &metadata).unwrap();
        fs::write(base.join("source-test.jar"), client).unwrap();
        cache_manifest(state, &manifest_fixture(vec![json!({
            "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(&metadata)),
        })]), false).await;
        let (_, metadata) = install_with_effective_source_resolved(
            state, None, "Pack", &config, "official", &|_| panic!("all files are cached"),
        ).await.unwrap();
        build_classpath(&metadata, root, "Pack").unwrap()
    }

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("inherited-client");
        let state = source_test_state(&directory);
        let child = directory.join("game").join("versions").join("Pack");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"source-test"}"#).unwrap();
        let public = child.join("Pack.jar");
        let private = child.join(".voxelight-client").join("Pack.jar");
        fs::write(&public, b"custom").unwrap();
        assert_eq!(prepare(&state, b"base-1").await, process_path_text(&private).unwrap());
        assert_eq!(fs::read(&private).unwrap(), b"base-1");
        assert_eq!(fs::read(&public).unwrap(), b"custom");

        // Reusing an identical but unrecorded jar does not confer ownership.
        fs::write(&public, b"base-1").unwrap();
        assert_eq!(prepare(&state, b"base-1").await, process_path_text(&public).unwrap());
        assert_eq!(prepare(&state, b"base-2").await, process_path_text(&private).unwrap());
        assert_eq!(fs::read(&public).unwrap(), b"base-1");
        assert_eq!(fs::read(&private).unwrap(), b"base-2");

        fs::remove_file(&public).unwrap();
        assert_eq!(prepare(&state, b"base-2").await, process_path_text(&public).unwrap());
        assert_eq!(prepare(&state, b"base-3").await, process_path_text(&public).unwrap());
        assert_eq!(fs::read(&public).unwrap(), b"base-3");
        fs::write(&public, b"edited").unwrap();
        assert_eq!(prepare(&state, b"base-4").await, process_path_text(&private).unwrap());
        assert_eq!(fs::read(&public).unwrap(), b"edited");
        assert_eq!(fs::read(&private).unwrap(), b"base-4");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fixed_download_destinations_ignore_metadata_paths_outside_libraries() {
    let root = source_test_directory("fixed-downloads");
    let mut entry = json!({
        "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
        "sha1": format!("{:x}", Sha1::digest(b"fixture")),
        "path": "options.txt"
    });
    for path in ["versions/base/base.jar", "assets/indexes/17.json", "assets/log_configs/client.xml"] {
        assert_eq!(download_from(&entry, &root, Some(path)).unwrap().path, root.join(path));
    }
    assert!(download_from(&entry, &root, None).is_err());
    let libraries = root.join("libraries");
    entry["path"] = json!("com/example/lib.jar");
    assert_eq!(download_from(&entry, &libraries, None).unwrap().path, libraries.join("com/example/lib.jar"));
    entry["path"] = json!("../options.txt");
    assert!(download_from(&entry, &libraries, None).is_err());
}

#[test]
fn ordinary_jars_with_native_classifiers_are_verified_and_on_the_classpath() {
    block_on(async {
        let root = source_test_directory("ordinary-natives");
        let state = source_test_state(&root);
        let libraries = root.join("libraries");
        for path in [Some("demo.jar"), None] {
            let mut library = json!({
                "name": "org.example:demo:1", "sha1": format!("{:x}", Sha1::digest(b"valid")),
                "natives": {"windows": "natives-windows"},
                "downloads": {"classifiers": {"natives-windows": {
                    "path": "native.jar", "url": "", "sha1": "a".repeat(40)
                }}}
            });
            if let Some(path) = path {
                library["downloads"]["artifact"] = json!({"path":path,"sha1":"invalid"});
                library.as_object_mut().unwrap().remove("name");
            }
            let jar = library_download(&state, &library, &libraries).await.unwrap().unwrap();
            assert_eq!(jar.path, libraries.join(path.unwrap_or("org/example/demo/1/demo-1.jar")));
            assert_eq!(native_download(&library, &libraries).unwrap().unwrap().path, libraries.join("native.jar"));
            fs::create_dir_all(jar.path.parent().unwrap()).unwrap();
            fs::write(&jar.path, b"wrong").unwrap();
            assert!(!file_valid(&jar).await.unwrap());
            fs::write(&jar.path, b"valid").unwrap();
            assert!(file_valid(&jar).await.unwrap());
            let classpath = build_classpath(&json!({"libraries": [library]}), &root, "fixture").unwrap();
            assert!(classpath.contains(jar.path.file_name().unwrap().to_str().unwrap()));
        }
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn follow_legacy_core_deduplicates_implicit_and_explicit_maven_paths() {
    let meta = json!({"libraries": [
        {"name":"org.lwjgl:lwjgl:3.1.6", "downloads":{"artifact":{
            "path":"org/lwjgl/lwjgl/3.1.6/lwjgl-3.1.6.jar"
        }}},
        {"name":"org.lwjgl:lwjgl:3.1.6", "sha1":"0123456789012345678901234567890123456789",
            "natives":{"windows":"natives-windows"},
            "downloads":{"classifiers":{"natives-windows":{"path":"windows.jar"}}}}
    ]});
    assert!(lwjgl_load_race(&meta));
}

#[test]
fn h1_retry_only_uses_the_active_windows_libraries() {
    let mut meta = json!({"libraries":[
        {"name":"org.lwjgl:lwjgl:3.3.5"},
        {"name":"org.lwjgl:lwjgl:3.3.5:natives-windows"},
        {"name":"org.lwjgl:lwjgl:3.3.1:natives-linux","rules":[{"action":"allow","os":{"name":"linux"}}]}
    ]});
    assert!(!lwjgl_load_race(&meta));
    meta["libraries"][0]["name"] = json!("org.lwjgl:lwjgl:3.3.1");
    assert!(!lwjgl_load_race(&meta), "mixed versions");
    meta["libraries"][1]["name"] = json!("org.lwjgl:lwjgl:3.3.1:natives-windows");
    assert!(lwjgl_load_race(&meta));
    meta["libraries"][1]["name"] = json!("org.lwjgl:lwjgl:3.3.1:natives-windows-arm64");
    assert!(!lwjgl_load_race(&meta), "missing active native");
    meta["libraries"][1] = json!({"name":"org.lwjgl:lwjgl:3.3.1","natives":{"windows":"natives-windows"},
        "downloads":{"classifiers":{"natives-windows":{"path":"windows.jar"}}}});
    assert!(lwjgl_load_race(&meta), "legacy extraction classifier");
}

#[test]
fn lwjgl_load_race_includes_3_1_6_and_stops_at_3_3_5() {
    let meta = |name: &str| {
        let coordinate = name.trim_end_matches("@jar");
        let pair = coordinate.strip_suffix(":natives-windows")
            .map(str::to_owned).unwrap_or_else(|| format!("{coordinate}:natives-windows"));
        json!({"libraries":[{"name":"org.ow2.asm:asm:9.2"},{"name":name},{"name":pair}]})
    };
    for name in [
        "org.lwjgl:lwjgl:3.1.6",
        "org.lwjgl:lwjgl:3.2.0",
        "org.lwjgl:lwjgl:3.2.2",
        "org.lwjgl:lwjgl:3.2.10",
        "org.lwjgl:lwjgl:3.3.0",
        "org.lwjgl:lwjgl:3.3.1",
        "org.lwjgl:lwjgl:3.3.2",
        "org.lwjgl:lwjgl:3.3.3:natives-windows",
        "org.lwjgl:lwjgl:3.3.4",
        // A Maven extension, as maven_path and library_key accept it.
        "org.lwjgl:lwjgl:3.3.1@jar",
        "org.lwjgl:lwjgl:3.2.2@jar",
        "org.lwjgl:lwjgl:3.3.3:natives-windows@jar",
    ] {
        assert!(lwjgl_load_race(&meta(name)), "{name}");
    }
    for name in [
        "org.lwjgl:lwjgl:3.3.5",
        "org.lwjgl:lwjgl:3.3.5@jar",
        "org.lwjgl:lwjgl:3.3.6:natives-windows",
        "org.lwjgl:lwjgl:3.3.10",
        "org.lwjgl:lwjgl:3.3",
        "org.lwjgl:lwjgl:3.3.unknown",
        "org.lwjgl:lwjgl:3.2",
        "org.lwjgl:lwjgl:3.1.5",
        "org.lwjgl:lwjgl:3.4.1",
        "org.lwjgl:lwjgl-glfw:3.3.1",
        "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209",
        "org.lwjgl:lwjgl:3.30.0",
    ] {
        assert!(!lwjgl_load_race(&meta(name)), "{name}");
    }
    assert!(!lwjgl_load_race(&json!({})));
}

#[test]
fn the_graphics_backend_line_marks_a_loaded_library() {
    assert!(graphics_backend_line("[12:57:20] [Render thread/INFO]: Backend library: LWJGL version 3.3.1 build 7"));
    assert!(graphics_backend_line("[main/INFO]: LWJGL Version: 3.2.1 build 12"));
    assert!(!graphics_backend_line("[12:57:14] [main/INFO]: Searching for graphics cards..."));
}

#[test]
fn legacy_lwjgl_native_only_entries_need_no_ordinary_jar() {
    block_on(async {
        let root = source_test_directory("legacy-natives");
        let state = source_test_state(&root);
        for version in ["2.9.1", "2.9.4-nightly-20150209"] {
            let name = format!("org.lwjgl.lwjgl:lwjgl-platform:{version}");
            let path = format!("org/lwjgl/lwjgl/lwjgl-platform/{version}/lwjgl-platform-{version}-natives-windows.jar");
            let library = json!({
                "name":name, "natives":{"linux":"natives-linux","osx":"natives-osx","windows":"natives-windows"},
                "downloads":{"classifiers":{"natives-windows":{"path":path,"url":format!("https://libraries.minecraft.net/{path}"),"sha1":"a".repeat(40)}}},
                "extract":{"exclude":["META-INF/"]}
            });
            let libraries = root.join("libraries");
            assert!(library_download(&state, &library, &libraries).await.unwrap().is_none());
            assert_eq!(native_download(&library, &libraries).unwrap().unwrap().path, libraries.join(path));
            // Only the client belongs on this classpath. The checkout path itself can contain "lwjgl".
            let classpath = build_classpath(&json!({"libraries":[library]}), &root, "fixture").unwrap();
            let client = client_jar_path(&root, "fixture", false).unwrap();
            assert_eq!(classpath, process_path_text(&client).unwrap());
        }
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn fb_review_explicit_artifact_path_does_not_require_a_maven_library_name() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-review-library-path");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game/libraries");
        fs::create_dir_all(&root).unwrap();
        let digest = "0123456789abcdef0123456789abcdef01234567";
        let relative = "com/example/custom-library/1.0/custom-library-1.0.jar";
        let url = "https://libraries.minecraft.net/com/example/custom-library/1.0/custom-library-1.0.jar";

        // A valid artifact hash: the explicit path is used directly and the
        // unusual library name must not be parsed as Maven coordinates.
        let library = json!({
            "name": "not a maven coordinate at all",
            "downloads": {"artifact": {
                "path": relative,
                "url": url,
                "sha1": digest,
                "size": 4,
            }}
        });
        let download = library_download_with_source(&state, &library, &root, "official")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(download.path, root.join(relative));
        assert_eq!(download.sha1, digest);

        // The legacy sidecar-checksum branch must not derive a Maven path
        // either when the artifact path is explicit.
        let server = TestServer::new(&[(
            "/libraries.minecraft.net/com/example/custom-library/1.0/custom-library-1.0.jar.sha1",
            200,
            digest.as_bytes(),
        )]);
        let resolver = server.resolver();
        let library = json!({
            "name": "also not a maven coordinate",
            "downloads": {"artifact": {
                "path": relative,
                "url": url,
                "size": 4,
            }}
        });
        let download =
            library_download_with_source_resolved(&state, &library, &root, "official", &resolver)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(download.path, root.join(relative));
        assert_eq!(download.sha1, digest);

        // Without an explicit path the fallback is still required and still
        // rejects a name that is not a Maven coordinate.
        let library = json!({
            "name": "also not a maven coordinate",
            "downloads": {"artifact": {
                "url": url,
                "sha1": digest,
                "size": 4,
            }}
        });
        assert!(
            library_download_with_source(&state, &library, &root, "official")
                .await
                .is_err()
        );

        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_launch_offline_unverified_profile_gives_offline_code_and_unlisted_id_keeps_behavior() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-launch-offline");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let local_bytes = serde_json::to_vec_pretty(&json!({
            "id": "1.21.1",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [],
            "_otherLauncher": "pcl2"
        }))
        .unwrap();
        let path = root.join("versions/1.21.1/1.21.1.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &local_bytes).unwrap();

        // Closed loopback server simulates offline mode.
        let server = TestServer::new(&[]);
        let address = server.address.clone();
        drop(server);
        let offline = |url: &str| TestServer::resolve(&address, url);

        // Offline with no cached manifest -> version.offlineUnverified (never profileConflict).
        let error = resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
            .await
            .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "version.offlineUnverified");
        assert_eq!(localized.params["id"], "1.21.1");
        assert_eq!(fs::read(&path).unwrap(), local_bytes);
        assert_eq!(crate::parts::file_count(path.parent().unwrap()), 1);

        // Offline with a cached manifest listing 1.21.1, but no verified profile copy yet ->
        // still version.offlineUnverified.
        let manifest = manifest_fixture(vec![json!({
            "id": "1.21.1",
            "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
            "sha1": "0123456789abcdef0123456789abcdef01234567",
        })]);
        cache_manifest(&state, &manifest, false).await;
        let error = resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
            .await
            .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "version.offlineUnverified");
        assert_eq!(localized.params["id"], "1.21.1");

        // Offline with a cached allowed manifest that lists other IDs but
        // not this standalone custom ID keeps the pre-existing error. The
        // offline code is only for an unknown listing or a listed vanilla ID.
        let custom_path = root.join("versions/custom-standalone/custom-standalone.json");
        fs::create_dir_all(custom_path.parent().unwrap()).unwrap();
        let custom_bytes =
            br#"{"id":"custom-standalone","mainClass":"com.example.CustomMain","libraries":[]}"#;
        fs::write(&custom_path, custom_bytes).unwrap();
        let error =
            resolve_metadata_resolved(&state, "custom-standalone", &root, "official", &offline)
                .await
                .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "internal.unexpected");
        assert_ne!(localized.code, "version.offlineUnverified");
        assert!(
            localized
                .detail
                .as_deref()
                .unwrap()
                .contains("原版元数据候选均失败"),
            "{:?}",
            localized.detail
        );
        assert_eq!(fs::read(&custom_path).unwrap(), custom_bytes);

        // Online with an ID that is in no Mojang manifest and has no inheritsFrom ->
        // keeps existing behaviour (not offlineUnverified, not profileConflict).
        let online_server = TestServer::new(&[(
            "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
            200,
            &manifest,
        )]);
        let online = online_server.resolver();
        let error = resolve_metadata_resolved(&state, "custom-standalone", &root, "official", &online)
            .await
            .unwrap_err();
        assert!(error.contains("此版本不在 Mojang 官方原版清单中"), "{error}");
        let localized = crate::errors::expected(error);
        assert_ne!(localized.code, "version.offlineUnverified");
        assert_ne!(localized.code, "version.profileConflict");
        assert_eq!(fs::read(&custom_path).unwrap(), custom_bytes);
        let scanned = scan_versions_with_data_dir(
            &Config {
                game_directory: root.to_string_lossy().into_owned(),
                ..Config::default()
            },
            Some(&state.data_dir),
        );
        let custom_entry = scanned.iter().find(|v| v.id == "custom-standalone").unwrap();
        assert!(!custom_entry.launchable);
        assert!(custom_entry
            .reason
            .as_deref()
            .unwrap()
            .contains("独立第三方版本缺少可验证的原版继承关系"));

        drop(online);
        drop(online_server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_launch_other_launcher_damaged_loader_and_missing_generated_artifact_return_coded_errors() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("fb-launch-loader-errors");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");

        // Corrupt PCL/HMCL-named Fabric profile gets version.loaderReinstall without network calls.
        let fabric_path =
            root.join("versions/1.21.1-fabric-0.19.3/1.21.1-fabric-0.19.3.json");
        fs::create_dir_all(fabric_path.parent().unwrap()).unwrap();
        let damaged = br#"{"id":"1.21.1-fabric-0.19.3","inheritsFrom":"#;
        fs::write(&fabric_path, damaged).unwrap();
        let server = TestServer::new(&[]);
        let resolver = server.resolver();
        let error = resolve_metadata_resolved(
            &state,
            "1.21.1-fabric-0.19.3",
            &root,
            "official",
            &resolver,
        )
        .await
        .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "version.loaderReinstall");
        assert_eq!(localized.params["id"], "1.21.1-fabric-0.19.3");
        assert_eq!(fs::read(&fabric_path).unwrap(), damaged);
        assert!(server.requests().is_empty());

        // Valid JSON with inheritsFrom but invalid mainClass on a known loader profile
        // also gets version.loaderReinstall.
        let invalid_main = br#"{"id":"1.21.1-fabric-0.19.3","inheritsFrom":"1.21.1","mainClass":"bad class!"}"#;
        fs::write(&fabric_path, invalid_main).unwrap();
        let error = resolve_metadata_resolved(
            &state,
            "1.21.1-fabric-0.19.3",
            &root,
            "official",
            &resolver,
        )
        .await
        .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "version.loaderReinstall");
        assert_eq!(localized.params["id"], "1.21.1-fabric-0.19.3");

        // Missing installer-generated artifact (empty URL) gets version.loaderArtifactMissing.
        let generated = Download {
            path: root.join("libraries/net/minecraft/client/1.21.1-srg.jar"),
            url: String::new(),
            sha1: "0123456789abcdef0123456789abcdef01234567".into(),
            size: Some(12),
        };
        let error = ensure_download_with_source_and_control_resolved(
            state.client().unwrap(),
            Ok(None),
            &generated,
            "official",
            None,
            &resolver,
        )
        .await
        .unwrap_err();
        assert_eq!(
            crate::errors::expected(error).code,
            "version.loaderArtifactMissing"
        );

        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn malformed_loader_gets_reinstall_guidance_without_fetching_metadata() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("damaged-loader-profile");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let path = root
            .join("versions/fabric-loader-0.7-source-test/fabric-loader-0.7-source-test.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let damaged = br#"{"id":"fabric-loader-0.7-source-test","inheritsFrom":"#;
        fs::write(&path, damaged).unwrap();
        let server = TestServer::new(&[]);
        let resolver = server.resolver();
        let error = resolve_metadata_resolved(
            &state,
            "fabric-loader-0.7-source-test",
            &root,
            "official",
            &resolver,
        )
        .await
        .unwrap_err();
        let localized = crate::errors::expected(error);
        assert_eq!(localized.code, "version.loaderReinstall");
        assert_eq!(localized.params["id"], "fabric-loader-0.7-source-test");
        assert_eq!(fs::read(&path).unwrap(), damaged);
        assert!(server.requests().is_empty());
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn damaged_official_profile_keeps_original_when_the_response_fails_sha1() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("invalid-official-profile-fetch");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
        let damaged = &canonical[..canonical.len() - 6];
        let path = root.join("versions/source-test/source-test.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, damaged).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(canonical)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, br#"{"id":"wrong"}"#),
        ]);
        let resolver = server.resolver();
        let outcome = resolve_metadata_resolved(&state, "source-test", &root, "official", &resolver).await;
        assert!(outcome.unwrap_err().contains("SHA-1"));
        assert_eq!(fs::read(&path).unwrap(), damaged);
        assert_eq!(crate::parts::file_count(path.parent().unwrap()), 1);
        assert_eq!(server.requests().len(), 2);
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn official_profile_publication_will_not_replace_a_new_destination() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("no-clobber-vanilla-profile");
        fs::create_dir_all(&directory).unwrap();
        let staged = directory.join("verified.json");
        let target = directory.join("version.json");
        fs::write(&staged, b"verified staged metadata").unwrap();
        fs::write(&target, b"user profile created before publication").unwrap();
        assert!(move_profile_to_vacant_path(&staged, &target).await.is_err());
        assert_eq!(
            fs::read(&target).unwrap(),
            b"user profile created before publication"
        );
        assert_eq!(fs::read(&staged).unwrap(), b"verified staged metadata");
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn launch_guard_c5_root_alias_rejects_version_directory_of_another_instance() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("c5-canonical-root");
        let state = source_test_state(&directory);
        let snapshot = state.snapshot().unwrap();
        let game = game_directory(&snapshot.config, "same-root", None).unwrap();
        fs::create_dir_all(&game).unwrap();
        state.games.fixture_running_directory(&game, Some("unrelated-instance-id"));
        let prepared = std::sync::atomic::AtomicBool::new(false);
        let task_id = state.control.reserve_launch("same-root", None).unwrap();
        let result = with_launch_preparation(&state, &task_id, "same-root", None, |_| async {
            prepared.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }).await;
        assert!(result.is_err(), "a second launch must not prepare the active game directory");
        assert!(!prepared.load(std::sync::atomic::Ordering::SeqCst));
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn fb_adopt_2_an_unlaunchable_folder_is_blocked_before_launch_preparation() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("blocked-launch");
        let state = source_test_state(&directory);
        let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
        let folder = root.join("versions/v");
        fs::create_dir_all(&folder).unwrap();
        state
            .update(|data| {
                data.instances.push(Instance {
                    id: "blocked".into(),
                    name: "Blocked".into(),
                    version_id: "v".into(),
                    game_directory: folder.to_string_lossy().into_owned(),
                    game_folder: root.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    isolated: true,
                    issue: Some("invalidMainClass".into()),
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        let task = state.control.reserve_launch("v", Some("blocked".to_string())).unwrap();
        let prepared = std::sync::atomic::AtomicBool::new(false);
        let result = with_launch_preparation(
            &state,
            &task,
            "v",
            Some("blocked"),
            |_| async {
                prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            crate::errors::expected(result).code,
            "instance.launchBlocked"
        );
        assert!(!prepared.load(std::sync::atomic::Ordering::SeqCst));
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn n6_repairable_missing_base_and_client_jar_states_still_prepare_launch() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("repairable-launch");
        let state = source_test_state(&directory);
        let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
        for issue in ["baseMissing", "clientJarMissing"] {
            let folder = root.join(format!("versions/{issue}"));
            fs::create_dir_all(&folder).unwrap();
            state
                .update(|data| {
                    data.instances.push(Instance {
                        id: issue.into(),
                        name: issue.into(),
                        version_id: issue.into(),
                        game_directory: folder.to_string_lossy().into_owned(),
                        game_folder: root.to_string_lossy().into_owned(),
                        kind: "version".into(),
                        isolated: true,
                        issue: Some(issue.into()),
                        ..Instance::default()
                    });
                    Ok(())
                })
                .unwrap();
            let task = state.control.reserve_launch(issue, Some(issue.into())).unwrap();
            let prepared = std::sync::atomic::AtomicBool::new(false);
            with_launch_preparation(&state, &task, issue, Some(issue), |_| async {
                prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap_or_else(|error| panic!("{issue} must still repair: {error}"));
            assert!(prepared.load(std::sync::atomic::Ordering::SeqCst), "{issue}");
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn n6_the_scan_reports_a_missing_vanilla_base_as_repairable() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("scan-base-missing");
        let state = source_test_state(&directory);
        let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
        let write = |id: &str, profile: Value, jar: bool| {
            let folder = root.join(format!("versions/{id}"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(format!("{id}.json")), profile.to_string()).unwrap();
            if jar {
                fs::write(folder.join(format!("{id}.jar")), b"client").unwrap();
            }
        };
        // A PCL/HMCL instance whose vanilla base folder is not there.
        write("MyPack", json!({ "id": "MyPack", "inheritsFrom": "1.20.1" }), false);
        // A child whose base is present but has no client jar yet.
        write("1.21.1", json!({
            "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        }), false);
        write("Child", json!({ "id": "Child", "inheritsFrom": "1.21.1" }), false);
        // A standalone vanilla folder missing its own jar.
        write("Lonely", json!({
            "id": "Lonely", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        }), false);
        // A profile that cannot be read stays blocked.
        let broken = root.join("versions/Broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("Broken.json"), b"{ not json").unwrap();

        let scanned = scan_versions_at_root(&root, "official", None);
        let code = |id: &str| {
            scanned
                .iter()
                .find(|version| version.id == id)
                .and_then(|version| version.reason_code.clone())
        };
        assert_eq!(code("MyPack").as_deref(), Some("baseMissing"));
        assert_eq!(code("Child").as_deref(), Some("baseMissing"));
        assert_eq!(code("Lonely").as_deref(), Some("clientJarMissing"));
        assert_eq!(code("Broken").as_deref(), Some("metadataInvalid"));

        // The instance records built from the same scan carry the codes,
        // and a launch of the PCL/HMCL instance is not blocked: launch
        // preparation installs the base, as it did before.
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let snapshot = state.snapshot().unwrap();
        let record = |id: &str| {
            snapshot
                .instances
                .iter()
                .find(|instance| instance.version_id == id)
                .cloned()
                .unwrap()
        };
        let pack = record("MyPack");
        assert_eq!(pack.issue.as_deref(), Some("baseMissing"));
        assert_eq!(record("Broken").issue.as_deref(), Some("metadataInvalid"));
        let task = state.control.reserve_launch("MyPack", Some(pack.id.clone())).unwrap();
        let prepared = std::sync::atomic::AtomicBool::new(false);
        with_launch_preparation(&state, &task, "MyPack", Some(&pack.id), |_| async {
            prepared.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
        assert!(prepared.load(std::sync::atomic::Ordering::SeqCst));
        let broken = record("Broken");
        let task = state.control.reserve_launch("Broken", Some(broken.id.clone())).unwrap();
        let blocked = with_launch_preparation(&state, &task, "Broken", Some(&broken.id), |_| async {
            Ok(())
        })
        .await
        .unwrap_err();
        assert_eq!(blocked, format!("{}metadataInvalid", crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX));
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn launch_preparation_restarts_after_cancellation_and_finishes_failures() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("launch-task");
        let state = source_test_state(&directory);
        let root = PathBuf::from(state.snapshot().unwrap().config.game_directory);
        let version = root.join("versions/source-test");
        fs::create_dir_all(&version).unwrap();
        let client = b"verified cached client";
        let metadata = serde_json::to_vec(&json!({
            "id": "source-test", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
            "downloads": {"client": {
                "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
                "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
            }}
        })).unwrap();
        fs::write(version.join("source-test.json"), &metadata).unwrap();
        fs::write(version.join("source-test.jar"), client).unwrap();
        cache_manifest(&state, &manifest_fixture(vec![json!({
            "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(&metadata)),
        })]), false).await;
        let cancelled = state.control.begin("install", "old", "Old").unwrap();
        state.control.cancel(&cancelled);
        state.control.finish(&cancelled, Some("cancelled"));
        for fail in [false, true, false] {
            let shared = &state;
            let task = state.control.reserve_launch("source-test", None).unwrap();
            let result = with_launch_preparation(&state, &task, "source-test", None, |snapshot| async move {
                shared.control.checkpoint().await?;
                let root = Path::new(&snapshot.config.game_directory);
                let metadata = resolve_metadata_with_source(shared, "source-test", root, &snapshot.config.download_source).await?;
                let download = download_from(&metadata["downloads"]["client"], root,
                    Some("versions/source-test/source-test.jar"))?;
                assert!(!ensure_download_with_source_and_control(&shared, &download,
                    &snapshot.config.download_source, Some(&shared.control)).await?);
                assert!(build_classpath(&metadata, root, "source-test")?.contains("source-test.jar"));
                if fail { Err("preparation failed".to_owned()) } else { Ok(()) }
            }).await;
            assert_eq!(result.is_err(), fail);
            assert!(state.operation.try_lock().is_ok());
        }
        let jobs = state.control.list();
        assert_eq!(jobs.iter().map(|job| job.status.as_str()).collect::<Vec<_>>(),
            ["cancelled", "completed", "failed", "completed"]);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn h02_cancelling_queued_launch_does_not_touch_an_unrelated_install() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("launch-cancel");
        let state = source_test_state(&directory);
        let guard = state.operation.lock().await;
        let install = state
            .control
            .begin("install", "source-test", "Fixture install")
            .unwrap();
        let launch = state.control.reserve_launch("source-test", None).unwrap();
        {
            let request =
                with_launch_preparation(&state, &launch, "source-test", None, |_| async {
                    Err::<(), _>("cancelled launch unexpectedly prepared".into())
                });
            tokio::pin!(request);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), &mut request)
                    .await
                    .is_err()
            );
            state.control.cancel(&launch);
            let error = tokio::time::timeout(Duration::from_secs(2), &mut request)
                .await
                .expect("cancel must not wait for the install lock")
                .unwrap_err();
            assert_eq!(error, crate::downloads::CANCELLED);
        }
        assert!(state.control.checkpoint().await.is_ok());
        assert!(state.operation.try_lock().is_err());
        let jobs = state.control.list();
        assert_eq!(
            (&jobs[0].id, jobs[0].status.as_str()),
            (&install, "running")
        );
        assert_eq!(
            (&jobs[1].id, jobs[1].status.as_str()),
            (&launch, "cancelled")
        );
        state.control.finish(&install, None);
        drop(guard);
        assert!(state
            .control
            .claim_launch(&launch, "source-test", None)
            .is_err());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn launch_reservation_cannot_be_retargeted_or_replayed() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("launch-reservation");
        let state = source_test_state(&directory);
        let task = state.control.reserve_launch("source-test", None).unwrap();
        for (wrong_version, wrong_instance) in [
            ("other-version", None),
            ("source-test", Some("other-instance")),
        ] {
            let result = with_launch_preparation(
                &state,
                &task,
                wrong_version,
                wrong_instance,
                |_| async { Ok(()) },
            )
            .await;
            assert_eq!(result.unwrap_err(), "任务不存在");
        }
        assert_eq!(state.control.list()[0].status, "queued");
        assert!(
            with_launch_preparation(&state, &task, "source-test", None, |_| async { Ok(()) })
                .await
                .is_ok()
        );
        assert!(
            with_launch_preparation(&state, &task, "source-test", None, |_| async { Ok(()) })
                .await
                .is_err()
        );
        assert_eq!(state.control.list()[0].status, "completed");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn cancellation_after_validation_failure_matches_the_launch_task_outcome() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("launch-outcome");
        let state = source_test_state(&directory);
        for cancel in [false, true] {
            let task = state.control.reserve_launch("source-test", None).unwrap();
            let result = with_launch_preparation(&state, &task, "source-test", None, |_| async {
                let failure = cancellable_account_check(&state.control, |_| async {
                    Err::<(), String>("profile timeout".into())
                }).await;
                // The user cancels during cleanup, after the last validation checkpoint.
                if cancel {
                    state.control.cancel(&task);
                }
                failure
            }).await;
            let job = state.control.list().into_iter().find(|job| job.id == task).unwrap();
            let error = if cancel { crate::downloads::CANCELLED } else { "profile timeout" };
            assert_eq!(job.status, if cancel { "cancelled" } else { "failed" });
            assert_eq!(result.unwrap_err(), error);
            assert_eq!(job.error.as_deref(), Some(error));
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn waiting_launch_uses_latest_snapshot_and_rejects_removed_instances() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("launch-snapshot");
        let state = source_test_state(&directory);
        state
            .update(|data| {
                data.instances.push(Instance {
                    id: "instance".into(),
                    version_id: "source-test".into(),
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        {
            let guard = state.operation.lock().await;
            let task = state.control.reserve_launch("source-test", None).unwrap();
            let request =
                with_launch_preparation(&state, &task, "source-test", None, |snapshot| async move {
                    Ok(snapshot.config.game_directory)
                });
            tokio::pin!(request);
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut request)
                    .await
                    .is_err()
            );
            let new_root = directory.join("new-game").to_string_lossy().into_owned();
            state
                .update(|data| {
                    data.config.game_directory = new_root.clone();
                    Ok(())
                })
                .unwrap();
            drop(guard);
            assert_eq!(request.await.unwrap(), new_root);
        }

        {
            let guard = state.operation.lock().await;
            let task = state.control.reserve_launch("source-test", Some("instance".into())).unwrap();
            let request =
                with_launch_preparation(&state, &task, "source-test", Some("instance"), |_| async {
                    Ok(())
                });
            tokio::pin!(request);
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut request)
                    .await
                    .is_err()
            );
            state
                .update(|data| {
                    data.instances.clear();
                    Ok(())
                })
                .unwrap();
            drop(guard);
            assert!(request.await.unwrap_err().contains("实例不存在"));
        }
        assert_eq!(state.control.list().len(), 2);
        assert_eq!(state.control.list()[1].status, "failed");
        assert!(state.operation.try_lock().is_ok());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn bmclapi_mapping_uses_exact_hosts_paths_and_queries() {
    for host in [
        "piston-meta.mojang.com",
        "piston-data.mojang.com",
        "launchermeta.mojang.com",
        "launcher.mojang.com",
    ] {
        assert_eq!(
            mapped_bmclapi_url(&format!("https://{host}/v1/packages/item.json?x=1&y=two"))
                .unwrap(),
            "https://bmclapi2.bangbang93.com/v1/packages/item.json?x=1&y=two"
        );
    }
    let hash = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        mapped_bmclapi_url(&format!(
            "https://resources.download.minecraft.net/01/{hash}"
        ))
        .unwrap(),
        format!("https://bmclapi2.bangbang93.com/assets/01/{hash}")
    );
    assert_eq!(
        mapped_bmclapi_url(
            "https://libraries.minecraft.net/com/example/library/1.0/library-1.0.jar"
        )
        .unwrap(),
        "https://bmclapi2.bangbang93.com/libraries/com/example/library/1.0/library-1.0.jar"
    );
}

#[test]
fn bmclapi_mapping_rejects_unsafe_or_unsupported_urls() {
    for url in [
        "not a url",
        "http://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        "https://piston-meta.mojang.com:444/mc/game/version_manifest_v2.json",
        "https://user:p%40ss@piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        "https://piston-meta.mojang.com.evil.example/mc/game/version_manifest_v2.json",
        "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar",
        "https://resources.download.minecraft.net/not-an-object",
        "https://resources.download.minecraft.net/01/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "https://libraries.minecraft.net/",
    ] {
        assert!(mapped_bmclapi_url(url).is_err(), "{url}");
    }
}

#[test]
fn download_candidates_follow_source_order_without_inventing_maven_mirrors() {
    let official = "https://piston-data.mojang.com/v1/objects/hash/client.jar";
    let mirror = "https://bmclapi2.bangbang93.com/v1/objects/hash/client.jar";
    let urls = |source| {
        download_url_candidates(official, source)
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.url)
            .collect::<Vec<_>>()
    };
    assert_eq!(urls("official"), vec![official]);
    assert_eq!(urls("auto"), vec![official, mirror]);
    assert_eq!(urls("bmclapi"), vec![mirror, official]);
    assert!(download_url_candidates(official, "unknown").is_err());
    assert!(download_url_candidates(mirror, "official").is_err());

    let maven = "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar";
    for source in ["official", "auto", "bmclapi"] {
        let candidates = download_url_candidates(maven, source).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].url, maven);
        assert!(!candidates[0].mirror);
    }
}

#[test]
fn loader_mirror_mappings_use_exact_paths_and_source_order() {
    for (official, path) in [
        ("https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml", "/maven/net/minecraftforge/forge/maven-metadata.xml"),
        ("https://files.minecraftforge.net/maven/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar", "/maven/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar"),
        ("https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml", "/maven/net/neoforged/neoforge/maven-metadata.xml"),
        ("https://maven.fabricmc.net/net/fabricmc/fabric-loader/maven-metadata.xml", "/maven/net/fabricmc/fabric-loader/maven-metadata.xml"),
        ("https://meta.fabricmc.net/v2/versions/loader/1.20.1", "/fabric-meta/v2/versions/loader/1.20.1"),
        ("https://authlib-injector.yushi.moe/artifact/42/authlib-injector.jar", "/mirrors/authlib-injector/artifact/42/authlib-injector.jar"),
    ] {
        let mirror = format!("{BMCLAPI_ORIGIN}{path}");
        assert_eq!(mapped_bmclapi_url(official).unwrap(), mirror);
        let urls = |source| download_url_candidates(official, source).unwrap().into_iter().map(|candidate| candidate.url).collect::<Vec<_>>();
        assert_eq!(urls("official"), vec![official]);
        assert_eq!(urls("auto"), vec![official, mirror.as_str()]);
        assert_eq!(urls("bmclapi"), vec![mirror.as_str(), official]);
    }
    for official in [
        "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar",
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
    ] {
        assert!(mapped_bmclapi_url(official).is_err());
        assert_eq!(download_url_candidates(official, "bmclapi").unwrap().len(), 1);
    }
}

#[test]
fn stale_mirror_list_checks_the_publisher_for_a_pinned_loader() {
    block_on(async {
        let url = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
        let mirror = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
        let publisher = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
        for (status, reply) in [(200, b"[2]".as_slice()), (500, b"offline".as_slice())] {
            let server = TestServer::new(&[(mirror, 200, b"[1]"), (publisher, status, reply)]);
            let result = fetch_loader_versions_resolved(
                &crate::storage::test_client(), url, 4096, "bmclapi", &server.resolver(), None,
                |versions| versions.contains(&2),
                |bytes| serde_json::from_slice::<Vec<u8>>(bytes).map_err(|e| e.to_string()),
            ).await;
            assert_eq!(server.requests(), [mirror, publisher]);
            if status == 200 {
                assert_eq!(result.unwrap().1, [2]);
            } else {
                assert!(result.is_err(), "an unavailable publisher cannot disprove the pin");
            }
        }
    });
}

#[test]
fn u0259_empty_mirror_metadata_falls_back_without_discarding_legitimate_empty_lists() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
        let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
        let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
        for (status, response, expected) in [(200, b"[1]".as_slice(), 1), (200, b"[]".as_slice(), 0), (500, b"unavailable".as_slice(), 0)] {
            let server = TestServer::new(&[(mirror_route, 200, b"[]"), (official_route, status, response)]);
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let (_, actual, candidate) = fetch_loader_versions_resolved(&client, official, 4096, "bmclapi", &server.resolver(), None, |_| true, |bytes| {
                serde_json::from_slice::<Vec<u8>>(bytes).map_err(|error| error.to_string())
            }).await.unwrap();
            assert_eq!(actual.len(), expected);
            assert_eq!(candidate.mirror, status != 200);
            assert_eq!(server.requests(), vec![mirror_route, official_route]);
        }
    });
}

#[test]
fn c8_loader_installs_use_the_strict_policy_even_for_mojang_libraries() {
    let mojang = "https://libraries.minecraft.net/com/example/lib/1.0/lib-1.0.jar";
    assert!(strict_loader_download(true, mojang), "a loader install must not use the permissive mirror client");
    assert!(!strict_loader_download(false, mojang), "ordinary game downloads keep their behaviour");
    assert!(strict_loader_download(false, "https://maven.minecraftforge.net/net/minecraftforge/forge/x.jar"));
    assert_eq!(candidate_label("https://maven.example.invalid/a.jar?sig=fixture-secret", true), "镜像（maven.example.invalid）");
    let label = candidate_label("https://libraries.minecraft.net/a.jar?sig=fixture-secret", false);
    assert!(!label.contains("fixture-secret") && !label.contains("a.jar"), "{label}");
}

#[test]
fn c8_matching_digest_with_the_wrong_size_is_rejected() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let body = b"fixture bytes";
        let route = "/maven.minecraftforge.net/net/test/sized.jar";
        let server = TestServer::new(&[(route, 200, body)]);
        let dir = crate::staging::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-size-{}", uuid::Uuid::new_v4()))).unwrap();
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let file = Download {
            path: dir.path().join("sized.jar"),
            sha1: format!("{:x}", Sha1::digest(body)),
            size: Some(body.len() as u64 + 1),
            url: "https://maven.minecraftforge.net/net/test/sized.jar".into(),
        };
        let resolver = server.resolver();
        let result = ensure_download_with_source_and_control_resolved(&client, Ok(None), &file, "official", None, &resolver).await;
        assert!(result.is_err(), "the declared size must be enforced even when the digest matches");
        assert!(!file.path.exists(), "nothing is published");
    });
}

#[test]
fn c8_failed_candidates_never_put_the_url_query_in_the_error() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let server = TestServer::new(&[]);
        let dir = crate::staging::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-errors-{}", uuid::Uuid::new_v4()))).unwrap();
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let file = Download {
            path: dir.path().join("lib.jar"),
            sha1: format!("{:x}", Sha1::digest(b"fixture")),
            size: Some(7),
            url: "https://libraries.minecraft.net/com/example/lib.jar?sig=fixture-secret".into(),
        };
        let resolver = server.resolver();
        let Err(error) = ensure_download_with_source_and_control_resolved(&client, Ok(Some(&client)), &file, "bmclapi", None, &resolver).await else {
            panic!("both candidates return 404");
        };
        assert!(!error.contains("fixture-secret") && !error.contains("sig="), "{error}");
        assert!(error.contains("libraries.minecraft.net"), "{error}");
    });
}

#[test]
fn u0259_refused_mirror_fallback_persists_sanitized_warning() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
        let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
        let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
        let server = TestServer::new(&[
            (mirror_route, 403, b"fixture-private-upstream-detail"),
            (official_route, 200, b"[1]"),
        ]);
        let dir = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let (_, versions, candidate) = fetch_loader_versions_resolved(
            &client, official, 4096, "bmclapi", &server.resolver(), Some(dir.path()),
            |_| true,
            |bytes| serde_json::from_slice::<Vec<u8>>(bytes).map_err(|error| error.to_string()),
        ).await.unwrap();
        assert_eq!(versions, [1]);
        assert!(!candidate.mirror);
        assert_eq!(server.requests(), vec![mirror_route, official_route]);
        let log = std::fs::read_to_string(dir.path().join("logs/launcher-current.log")).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].split_once(" [warn] ").unwrap().1,
            "BMCLAPI loader metadata rejected or unavailable; trying remaining sources");
    });
}

#[test]
fn loader_mirror_rejects_invalid_metadata_and_falls_back_to_publisher() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
        let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
        let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
        let expected = br#"[{"loader":{"version":"0.15.11"}}]"#;
        let server = TestServer::new(&[(mirror_route, 200, b"invalid metadata"), (official_route, 200, expected)]);
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let resolver = server.resolver();
        let (bytes, result, candidate) = fetch_bytes_candidates_resolved(
            &client, official, 4096, "bmclapi", &resolver, None,
            |bytes| {
                let json = parse_json(bytes)?;
                json[0]["loader"]["version"].as_str().map(str::to_owned).ok_or("fixture version missing".into())
            },
        ).await.unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(result, "0.15.11");
        assert!(!candidate.mirror);
        assert_eq!(server.requests(), vec![mirror_route, official_route]);
    });
}

#[test]
fn official_installer_sidecar_is_not_mappable_and_fails_closed() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar";
        let sidecar = format!("{official}.sha1");
        let official_sha = "/maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar.sha1";
        let mirror_sha = "/bmclapi2.bangbang93.com/maven/net/minecraftforge/fixture-installer.jar.sha1";
        let valid = format!("{:x}", Sha1::digest(b"fixture installer"));
        for source in ["official", "auto", "bmclapi"] {
            let urls = download_url_candidates(&sidecar, source).unwrap();
            assert_eq!(urls.len(), 1);
            assert_eq!(urls[0].url, sidecar);
            assert!(!urls[0].mirror);
        }
        assert!(mapped_bmclapi_url(&sidecar).is_err());
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        for (status, body, expected) in [(500, b"not available".as_slice(), false), (200, b"invalid digest", false), (200, valid.as_bytes(), true)] {
            let server = TestServer::new(&[(official_sha, status, body), (mirror_sha, 200, valid.as_bytes())]);
            let actual = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await;
            if expected {
                assert_eq!(actual.unwrap(), valid);
            } else {
                assert!(actual.unwrap_err().contains("切换到官方源"));
            }
            assert_eq!(server.requests(), vec![official_sha]);
        }
        // The publisher has no installer of that version: that is said as it is, not as a mirror problem.
        let server = TestServer::new(&[(official_sha, 404, b"not found".as_slice()), (mirror_sha, 200, valid.as_bytes())]);
        let missing = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await.unwrap_err();
        assert!(missing_on_service(&missing), "{missing}");
        assert_eq!(server.requests(), vec![official_sha]);
    });
}

#[test]
fn loader_mirror_rejects_mismatched_installer_bytes_then_fetches_publisher_jar() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://maven.neoforged.net/releases/net/neoforged/fixture-installer.jar";
        let sha_route = "/maven.neoforged.net/releases/net/neoforged/fixture-installer.jar.sha1";
        let official_route = "/maven.neoforged.net/releases/net/neoforged/fixture-installer.jar";
        let mirror_route = "/bmclapi2.bangbang93.com/maven/net/neoforged/fixture-installer.jar";
        let valid = b"unexecutable fixture A";
        let invalid = b"unexecutable fixture B";
        let digest = format!("{:x}", Sha1::digest(valid));
        let server = TestServer::new(&[(sha_route, 200, digest.as_bytes()), (mirror_route, 200, invalid), (official_route, 200, valid)]);
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let dir = crate::staging::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-mirror-{}", uuid::Uuid::new_v4()))).unwrap();
        let resolver = server.resolver();
        let file = Download {
            path: dir.path().join("fixture-installer.jar"),
            sha1: fetch_official_installer_sha1_resolved(&client, official, &resolver).await.unwrap(),
            size: None,
            url: official.into(),
        };
        assert!(ensure_download_with_source_and_control_resolved(&client, Ok(None), &file, "bmclapi", None, &resolver).await.unwrap());
        assert_eq!(fs::read(&file.path).unwrap(), valid);
        assert_eq!(server.requests(), vec![sha_route, mirror_route, official_route]);
    });
}

#[test]
fn a_file_the_service_does_not_have_is_told_apart_from_other_failures() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let route = "/meta.fabricmc.net/v2/versions/loader/1.21.1/0.0.1/profile/json";
        let url = "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.0.1/profile/json";
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        // Fabric answers 400 for a loader version it does not know; Quilt and the Maven servers 404.
        for (status, missing) in [(400, true), (404, true), (410, true), (403, false), (500, false), (502, false)] {
            let server = TestServer::new(&[(route, status, b"no loader version found for 0.0.1".as_slice())]);
            let error = fetch_bytes_once(&client, url, 1024, &server.resolver()).await.unwrap_err();
            assert_eq!(missing_on_service(&error), missing, "{status}: {error}");
        }
    });
    for other in ["元数据请求失败：error sending request", "下载失败（HTTP 404）", METADATA_TOO_LARGE, ""] {
        assert!(!missing_on_service(other), "{other}");
    }
}

#[test]
fn official_installer_sidecar_rejects_cross_origin_response() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let official = "https://maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar";
        let official_sha = "/maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar.sha1";
        let digest = format!("{:x}", Sha1::digest(b"fixture installer"));
        let other = TestServer::new(&[("/sidecar", 200, digest.as_bytes())]);
        let location = format!("http://{}/sidecar", other.address);
        let server = TestServer::new(&[(official_sha, 302, location.as_bytes())]);
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let error = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await.unwrap_err();
        assert!(error.contains("SHA-1"));
        assert_eq!(server.requests(), vec![official_sha]);
        assert_eq!(other.requests(), vec!["/sidecar"]);
    });
}

#[test]
fn mirror_file_redirects_require_https_443_and_no_credentials() {
    assert!(validate_mirror_file_redirect("https://bmclapi2.bangbang93.com/file").is_ok());
    assert!(validate_mirror_file_redirect("https://cdn.example/file").is_ok());
    for url in [
        "http://cdn.example/file",
        "https://cdn.example:444/file",
        "https://user@cdn.example/file",
        "https://cdn.example/file#fragment",
    ] {
        assert!(validate_mirror_file_redirect(url).is_err(), "{url}");
    }
}

#[test]
fn manifest_requires_both_advertised_versions() {
    assert!(parse_manifest(&manifest_fixture(vec![])).is_err());
    let value = json!({
        "latest":{"release":"source-test","snapshot":"missing"},
        "versions":[{"id":"source-test","type":"release","url":"https://piston-meta.mojang.com/v.json","sha1":"a".repeat(40)}]
    });
    assert!(validate_manifest(&value).is_err());
}

#[test]
fn advertised_manifest_versions_require_selectable_types() {
    let mut value = json!({
        "latest":{"release":"stable","snapshot":"stable"},
        "versions":[{"id":"stable","url":"https://piston-meta.mojang.com/stable.json","sha1":"a".repeat(40)}]
    });
    assert!(validate_manifest(&value).is_err(), "untyped release is not selectable");
    for kind in ["snapshot", "old_beta", "unknown"] {
        value["versions"][0]["type"] = json!(kind);
        assert!(validate_manifest(&value).is_err(), "{kind}");
    }
    value["versions"][0]["type"] = json!("release");
    assert!(validate_manifest(&value).is_ok(), "both IDs may refer to the latest release");
    value["latest"]["snapshot"] = json!("preview");
    value["versions"].as_array_mut().unwrap().push(json!({
        "id":"preview", "url":"https://piston-meta.mojang.com/preview.json", "sha1":"b".repeat(40)
    }));
    assert!(validate_manifest(&value).is_err());
    value["versions"][1]["type"] = json!("release");
    assert!(validate_manifest(&value).is_err());
    value["versions"][1]["type"] = json!("snapshot");
    assert!(validate_manifest(&value).is_ok());
}

#[test]
fn manifest_schema_preserves_official_entry_urls() {
    let official = parse_json(&manifest_fixture(vec![json!({
        "id": "source-test",
        "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
        "sha1": "0123456789abcdef0123456789abcdef01234567",
    })]))
    .unwrap();
    assert!(validate_manifest(&official).is_ok());
    let mirrored = parse_json(&manifest_fixture(vec![json!({
        "id": "source-test",
        "url": "https://bmclapi2.bangbang93.com/v1/packages/source-test.json",
        "sha1": "0123456789abcdef0123456789abcdef01234567",
    })]))
    .unwrap();
    assert!(validate_manifest(&mirrored).is_err());
}

#[test]
fn official_source_rebuilds_a_mirror_cache_chain_then_works_offline() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("source-switch");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let official = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"type":"release"}"#;
        let mirror = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"type":"snapshot"}"#;
        let manifest = |bytes: &[u8]| manifest_fixture(vec![json!({
            "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(bytes)),
        })]);
        let mirror_manifest = manifest(mirror);
        let server = TestServer::new(&[
            ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror_manifest),
            ("/bmclapi2.bangbang93.com/v1/packages/source-test.json", 200, mirror),
        ]);
        official_metadata_with_resolver(&state, "source-test", &root, "bmclapi", &server.resolver()).await.unwrap();
        let address = server.address.clone();
        drop(server);
        let offline = |url: &str| TestServer::resolve(&address, url);
        for source in ["auto", "bmclapi"] {
            assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, source, &offline)
                .await.unwrap()["type"], "snapshot");
        }
        assert!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline).await.is_err());
        assert!(manifest_with_resolver(&state, "official", &offline).await.is_err());
        let official_manifest = manifest(official);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &official_manifest),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, official),
        ]);
        assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, "official", &server.resolver())
            .await.unwrap()["type"], "release");
        assert_eq!(server.requests().len(), 2);
        let address = server.address.clone();
        drop(server);
        let offline = |url: &str| TestServer::resolve(&address, url);
        assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline)
            .await.unwrap()["type"], "release");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn legacy_manifest_cache_has_unknown_origin_and_requires_official_revalidation() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("legacy-cache");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": format!("{:x}", Sha1::digest(metadata)),
        })]);
        fs::create_dir_all(root.join("versions/source-test")).unwrap();
        fs::write(root.join("versions/source-test/source-test.json"), metadata).unwrap();
        fs::write(state.data_dir.join("official-version-manifest.json"), manifest).unwrap();
        let server = TestServer::new(&[]);
        let address = server.address.clone();
        drop(server);
        let offline = |url: &str| TestServer::resolve(&address, url);
        for source in ["auto", "bmclapi"] {
            official_metadata_with_resolver(&state, "source-test", &root, source, &offline).await.unwrap();
            manifest_with_resolver(&state, source, &offline).await.unwrap();
        }
        assert!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline).await.is_err());
        assert!(manifest_with_resolver(&state, "official", &offline).await.is_err());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn oversized_manifest_caches_are_ignored() {
    block_on(async {
        let dir = source_test_directory("oversized-cache");
        let state = source_test_state(&dir);
        let mut bytes = manifest_fixture(vec![json!({
            "id":"source-test","url":"https://piston-meta.mojang.com/version.json","sha1":"a".repeat(40)
        })]);
        bytes.resize(MAX_MANIFEST_BYTES as usize + 1, b' ');
        let file = manifest_cache_file(false);
        fs::write(dir.join(file), bytes).unwrap();
        let sync = read_manifest_cache_sync(&dir, file);
        let asynchronous = read_manifest_cache(&state, file).await;
        assert!(sync.is_none() && asynchronous.is_none());
        drop(state);
        fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn aurora_oversized_manifests_invalidate_the_preferred_source_in_every_fetch_path() {
    block_on(async {
        let directory = source_test_directory("oversized-manifest");
        // Read the entire 16 MiB plus one byte even on a busy builder. Bound
        // connection and read stalls without racing a total transfer deadline.
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .read_timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let state = source_test_state_with_client(&directory, client);
        let limit = MAX_MANIFEST_BYTES + 1;
        let declared = Scripted::status(200).without_length().with_headers(vec![("Content-Length", limit.to_string())]);
        let streamed = Scripted::status(200).without_length().with_body(vec![b' '; limit]);
        let official = RangeServer::new(vec![declared.clone(), streamed, declared.clone(), declared]);
        let mirror = RangeServer::repeating(vec![Scripted::status(500)]);
        let resolver = two_servers(&official, &mirror);
        let mut stale = Vec::new();
        for path in ["declared", "streamed", "prefetch", "profile"] {
            *state.source_verdict.lock().await = Some(crate::source_select::rank(
                Some(Duration::from_millis(10)), None, std::time::Instant::now(),
            ));
            match path {
                "prefetch" => {
                    assert!(!is_official_id_in_allowed_manifests(
                        &state, "fixture", "auto", &resolver, None, &mut None,
                    ).await.unwrap());
                }
                "profile" => {
                    assert!(official_metadata_with_resolver(&state, "fixture", &directory, "auto", &resolver).await.is_err());
                }
                _ => {
                    let error = manifest_with_resolver(&state, "auto", &resolver).await.unwrap_err();
                    assert!(error.contains("元数据超出大小限制"), "{path}: {error}");
                }
            }
            if state.source_verdict.lock().await.is_some() {
                stale.push(path);
            }
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
        assert_eq!(official.count(), 4);
        assert!(stale.is_empty(), "oversized manifest kept the previous verdict in {stale:?}");
    });
}

#[test]
fn manifest_bad_json_falls_back_and_valid_cache_works_offline() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("manifest-cache");
        let state = source_test_state(&directory);
        let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": metadata_url,
            "sha1": "0123456789abcdef0123456789abcdef01234567",
        })]);
        let server = TestServer::new(&[
            (
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                200,
                b"{not json",
            ),
            (
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                200,
                &manifest,
            ),
        ]);
        let resolver = server.resolver();
        *state.source_verdict.lock().await = Some(crate::source_select::rank(
            Some(Duration::from_millis(10)), None, std::time::Instant::now(),
        ));
        let value = manifest_with_resolver(&state, "auto", &resolver)
            .await
            .unwrap();
        assert!(state.source_verdict.lock().await.is_none(), "a bad manifest invalidates the preferred source");
        assert_eq!(value["versions"][0]["url"], metadata_url);
        assert_eq!(
            server.requests(),
            vec![
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
            ]
        );
        assert_eq!(
            fs::read(state.data_dir.join("version-manifest-bmclapi.json")).unwrap(),
            manifest
        );
        let address = server.address.clone();
        drop(resolver);
        drop(server);
        let offline_resolver = |url: &str| TestServer::resolve(&address, url);
        let cached = manifest_with_resolver(&state, "auto", &offline_resolver)
            .await
            .unwrap();
        assert_eq!(cached["versions"][0]["url"], metadata_url);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn official_metadata_hash_failure_falls_back_without_changing_expected_hash() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("metadata-hash");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
        let manifest = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": metadata_url,
            "sha1": format!("{:x}", Sha1::digest(metadata)),
        })]);
        let server = TestServer::new(&[
            (
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                200,
                &manifest,
            ),
            (
                "/piston-meta.mojang.com/v1/packages/source-test.json",
                200,
                br#"{"id":"wrong","mainClass":"net.minecraft.client.main.Main"}"#,
            ),
            (
                "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                200,
                metadata,
            ),
        ]);
        let resolver = server.resolver();
        let resolved = official_metadata_with_resolver(
            &state,
            "source-test",
            &root,
            "auto",
            &resolver,
        )
        .await
        .unwrap();
        assert_eq!(resolved["id"], "source-test");
        assert_eq!(
            server.requests(),
            vec![
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                "/piston-meta.mojang.com/v1/packages/source-test.json",
                "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
            ]
        );
        assert_eq!(
            fs::read(root.join("versions/source-test/source-test.json")).unwrap(),
            metadata
        );
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn official_metadata_missing_version_uses_next_manifest_candidate() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("metadata-missing");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
        let present = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": metadata_url,
            "sha1": format!("{:x}", Sha1::digest(metadata)),
        })]);
        let missing = manifest_fixture(vec![json!({
            "id": "other", "url": "https://piston-meta.mojang.com/other.json", "sha1": "a".repeat(40)
        })]);
        let server = TestServer::new(&[
            (
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                200,
                &missing,
            ),
            (
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                200,
                &present,
            ),
            (
                "/piston-meta.mojang.com/v1/packages/source-test.json",
                200,
                metadata,
            ),
        ]);
        let resolver = server.resolver();
        official_metadata_with_resolver(&state, "source-test", &root, "auto", &resolver)
            .await
            .unwrap();
        assert_eq!(
            server.requests(),
            vec![
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                "/piston-meta.mojang.com/v1/packages/source-test.json",
            ]
        );
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn java_index_cannot_replace_a_publisher_digest_and_mirror_first_stays_local() {
    block_on(async {
        let directory = source_test_directory("runtime-index");
        let state = source_test_state(&directory);
        let make_index = |hash: &str, url: Option<&str>| {
            serde_json::to_vec(&json!({"windows-x64":{"java-runtime-gamma":[{
                "version":{"name":"17.0.1"}, "manifest":{"sha1":hash.repeat(40),"url":url}
            }]}})).unwrap()
        };
        let official = make_index("a", None);
        let mirror = make_index("b", Some("https://piston-meta.mojang.com/fixture.json"));
        let path = reqwest::Url::parse(JAVA_RUNTIME_INDEX).unwrap().path().to_owned();
        let official_path = format!("/piston-meta.mojang.com{path}");
        let mirror_path = format!("/bmclapi2.bangbang93.com{path}");
        for source in ["auto", "bmclapi"] {
            let server = TestServer::new(&[(&official_path, 200, &official), (&mirror_path, 200, &mirror)]);
            let result = java_runtime_index(&state, "java-runtime-gamma", source, &server.resolver()).await;
            if source == "auto" {
                assert!(result.unwrap_err().contains("SHA-1"));
                assert_eq!(server.requests(), [official_path.as_str(), mirror_path.as_str()]);
            } else {
                assert_eq!(result.unwrap()["manifest"]["sha1"], "b".repeat(40));
                assert_eq!(server.requests(), [mirror_path.as_str()]);
            }
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn verified_library_sidecar_survives_restart_for_an_unchanged_profile() {
    block_on(async {
        let directory = source_test_directory("verified-sidecar");
        let state = source_test_state(&directory);
        let config = state.snapshot().unwrap().config;
        let game = Path::new(&config.game_directory);
        let library = json!({"name":"org.example:demo:1","url":"https://maven.fabricmc.net/"});
        let profile = game.join("versions/custom/custom.json");
        let bytes = serde_json::to_vec(&json!({
            "id":"custom", "inheritsFrom":"fixture", "mainClass":"group.Main", "libraries":[library]
        })).unwrap();
        fs::create_dir_all(profile.parent().unwrap()).unwrap();
        fs::write(&profile, &bytes).unwrap();
        let parent = serde_json::to_vec(&json!({
            "id":"fixture", "mainClass":"net.minecraft.client.main.Main", "libraries":[],
            "downloads":{"client":{"url":"https://piston-data.mojang.com/client.jar",
                "size":6,"sha1":format!("{:x}", Sha1::digest(b"client"))}}
        })).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id":"fixture", "url":"https://piston-meta.mojang.com/fixture.json",
            "sha1":format!("{:x}", Sha1::digest(&parent))
        })]);
        let hash = format!("{:x}", Sha1::digest(b"demo"));
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/fixture.json", 200, &parent),
            ("/piston-data.mojang.com/client.jar", 200, b"client"),
            ("/maven.fabricmc.net/org/example/demo/1/demo-1.jar.sha1", 200, hash.as_bytes()),
            ("/maven.fabricmc.net/org/example/demo/1/demo-1.jar", 200, b"demo"),
        ]);
        install_with_effective_source_resolved(&state, None, "custom", &config, "official", &server.resolver()).await.unwrap();
        assert_eq!(fs::read(profile).unwrap(), bytes);
        drop(state);
        let state = source_test_state(&directory);
        let libraries = game.join("libraries");
        let offline = |_: &str| String::new();
        let cached = library_download_with_source_resolved(&state, &library, &libraries, "official", &offline)
            .await.expect("verified library should need no second sidecar request").unwrap();
        assert_eq!(cached.sha1, hash);
        let (staged, pending) = resolve_library_download(
            &state, &library, &directory.join("stage/libraries"), Some(&libraries), "official", &offline,
        ).await.unwrap().unwrap();
        assert_eq!(staged.sha1, hash);
        assert!(pending.is_none());
        let mut changed = library.clone();
        changed["sha1"] = "a".repeat(40).into();
        assert_eq!(library_download(&state, &changed, &libraries).await.unwrap().unwrap().sha1, "a".repeat(40));
        changed = library.clone();
        changed["url"] = "https://libraries.minecraft.net/".into();
        assert!(library_download_with_source_resolved(&state, &changed, &libraries, "official", &offline).await.is_err());
        changed = library.clone();
        changed["name"] = "org.example:other:1".into();
        changed["downloads"] = json!({"artifact":{"path":"org/example/demo/1/demo-1.jar"}});
        assert!(library_download_with_source_resolved(&state, &changed, &libraries, "official", &offline).await.is_err());
        fs::write(cached.path, b"bad!").unwrap();
        assert!(library_download_with_source_resolved(&state, &library, &libraries, "official", &offline).await.is_err());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn library_sidecar_uses_one_digest_for_every_artifact_candidate() {
    block_on(async {
        let directory = source_test_directory("sidecar-publisher");
        let state = source_test_state(&directory);
        let library = json!({"name":"org.example:demo:1"});
        let publisher = "/libraries.minecraft.net/org/example/demo/1/demo-1.jar.sha1";
        let mirror = "/bmclapi2.bangbang93.com/libraries/org/example/demo/1/demo-1.jar.sha1";
        let official_hash = format!("{:x}", Sha1::digest(b"official"));
        let mirror_hash = format!("{:x}", Sha1::digest(b"mirror"));
        let official_jar = publisher.trim_end_matches(".sha1");
        let mirror_jar = mirror.trim_end_matches(".sha1");
        for source in ["auto", "bmclapi"] {
            let server = TestServer::new(&[
                (publisher, 200, official_hash.as_bytes()), (mirror, 200, mirror_hash.as_bytes()),
                (official_jar, 404, b""), (mirror_jar, 200, b"mirror"),
            ]);
            let jar = library_download_with_source_resolved(&state, &library, &directory, source, &server.resolver())
                .await.unwrap().unwrap();
            let result = ensure_download_with_source_and_control_resolved(
                state.client().unwrap(), state.mirror_client().map(Some), &jar, source, None, &server.resolver(),
            ).await;
            if source == "auto" {
                assert_eq!(jar.sha1, official_hash);
                assert!(result.unwrap_err().contains("SHA-1"));
                assert!(!jar.path.exists());
                assert_eq!(server.requests(), [publisher, official_jar, mirror_jar]);
            } else {
                assert_eq!(jar.sha1, mirror_hash);
                assert!(result.unwrap());
                assert_eq!(server.requests(), [mirror, mirror_jar]);
            }
        }
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn prefetched_parent_digest_survives_an_unusable_publisher_url() {
    block_on(async {
        let directory = source_test_directory("prefetched-publisher");
        let state = source_test_state(&directory);
        fs::create_dir_all(directory.join("versions/child")).unwrap();
        fs::write(directory.join("versions/child/child.json"), br#"{"id":"child","inheritsFrom":"fixture"}"#).unwrap();
        let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let publisher = manifest_fixture(vec![json!({"id":"fixture", "sha1":"a".repeat(40)})]);
        let mirror = manifest_fixture(vec![json!({
            "id":"fixture","url":"https://piston-meta.mojang.com/v1/packages/fixture.json",
            "sha1":format!("{:x}", Sha1::digest(bytes))
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &publisher),
            ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror),
            ("/piston-meta.mojang.com/v1/packages/fixture.json", 200, bytes),
        ]);
        let error = resolve_metadata_resolved(&state, "child", &directory, "auto", &server.resolver()).await.unwrap_err();
        assert!(error.contains("SHA-1"), "{error}");
        assert_eq!(server.requests().len(), 2);
        assert!(!directory.join(manifest_cache_file(true)).exists());
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn validated_official_manifest_can_refresh_a_stale_digest() {
    block_on(async {
        let dir = source_test_directory("publisher-refresh");
        let state = source_test_state(&dir);
        let bytes = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let manifest = |sha1: String| manifest_fixture(vec![json!({
            "id":"source-test","url":"https://piston-meta.mojang.com/v1/packages/source-test.json","sha1":sha1
        })]);
        let fresh = manifest(format!("{:x}", Sha1::digest(bytes)));
        cache_manifest(&state, &manifest("a".repeat(40)), false).await;
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &fresh),
            ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, bytes),
        ]);
        official_metadata_with_resolver(&state, "source-test", &dir, "official", &server.resolver()).await.unwrap();
        assert_eq!(fs::read(dir.join(manifest_cache_file(false))).unwrap(), fresh);
        drop(state);
        fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn incomplete_publisher_cache_keeps_its_digest_but_cannot_supply_the_catalog() {
    block_on(async {
        let directory = source_test_directory("incomplete-publisher");
        let state = source_test_state(&directory);
        let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let mirror = manifest_fixture(vec![json!({
            "id":"fixture","type":"release","url":"https://piston-meta.mojang.com/v1/packages/fixture.json",
            "sha1":format!("{:x}", Sha1::digest(bytes))
        })]);
        let mut publisher = parse_json(&mirror).unwrap();
        publisher["latest"]["snapshot"] = json!("missing");
        let incomplete_refresh = serde_json::to_vec(&publisher).unwrap();
        publisher["versions"][0]["sha1"] = json!("a".repeat(40));
        fs::write(directory.join(manifest_cache_file(false)), publisher.to_string()).unwrap();
        fs::write(directory.join(manifest_cache_file(true)), &mirror).unwrap();
        fs::create_dir_all(directory.join("versions/fixture")).unwrap();
        fs::write(directory.join("versions/fixture/fixture.json"), bytes).unwrap();
        let manifests = read_cached_manifests_sync(&directory, "bmclapi");
        assert!(verify_bytes_against_manifests(bytes, "fixture", &manifests).is_none());
        let offline = TestServer::new(&[]);
        for source in ["official", "bmclapi"] {
            assert!(manifest_with_resolver(&state, source, &offline.resolver()).await.is_err());
        }
        let server = TestServer::new(&[("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror)]);
        let error = official_metadata_with_resolver(&state, "fixture", &directory, "bmclapi", &server.resolver()).await.unwrap_err();
        assert!(error.contains("SHA-1"), "{error}");

        // Looking up an unknown child can prefetch an incomplete publisher response.
        // Only a validated refresh can supersede the parent's disk pin.
        fs::create_dir_all(directory.join("versions/child")).unwrap();
        fs::write(directory.join("versions/child/child.json"), br#"{"id":"child","inheritsFrom":"fixture"}"#).unwrap();
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &incomplete_refresh),
            ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror),
        ]);
        let error = resolve_metadata_resolved(&state, "child", &directory, "auto", &server.resolver()).await.unwrap_err();
        assert!(error.contains("SHA-1"), "{error}");
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn cached_publisher_digest_wins_even_with_mirror_first() {
    block_on(async {
        let directory = source_test_directory("cached-publisher");
        let state = source_test_state(&directory);
        let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let make_manifest = |digest: String| manifest_fixture(vec![json!({
            "id":"fixture","url":"https://piston-meta.mojang.com/v1/packages/fixture.json","sha1":digest
        })]);
        let mirror = make_manifest(format!("{:x}", Sha1::digest(bytes)));
        fs::write(directory.join(manifest_cache_file(false)), make_manifest("a".repeat(40))).unwrap();
        fs::write(directory.join(manifest_cache_file(true)), &mirror).unwrap();
        fs::create_dir_all(directory.join("versions/fixture")).unwrap();
        fs::write(directory.join("versions/fixture/fixture.json"), bytes).unwrap();
        let manifests = read_cached_manifests_sync(&directory, "bmclapi");
        assert!(verify_bytes_against_manifests(bytes, "fixture", &manifests).is_none());
        let offline = TestServer::new(&[]);
        let cached = manifest_with_resolver(&state, "bmclapi", &offline.resolver()).await.unwrap();
        assert_eq!(cached["versions"][0]["sha1"], "a".repeat(40));
        let server = TestServer::new(&[("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror)]);
        let error = official_metadata_with_resolver(&state, "fixture", &directory, "bmclapi", &server.resolver()).await.unwrap_err();
        assert!(error.contains("SHA-1"));
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn metadata_candidates_never_borrow_a_hash_from_another_manifest_chain() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("metadata-chain");
        let state = source_test_state(&directory.join("data"));
        let root = directory.join("game");
        let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
        let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
        let wrong = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": metadata_url,
            "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        })]);
        let correct = manifest_fixture(vec![json!({
            "id": "source-test",
            "url": metadata_url,
            "sha1": format!("{:x}", Sha1::digest(metadata)),
        })]);
        let server = TestServer::new(&[
            (
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                200,
                &wrong,
            ),
            (
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                200,
                &correct,
            ),
            (
                "/piston-meta.mojang.com/v1/packages/source-test.json",
                200,
                metadata,
            ),
            (
                "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                200,
                metadata,
            ),
        ]);
        let resolver = server.resolver();
        let error = official_metadata_with_resolver(&state, "source-test", &root, "auto", &resolver)
            .await
            .unwrap_err();
        assert!(error.contains("SHA-1"));
        assert!(!root.join("versions/source-test/source-test.json").exists());
        assert!(!state.data_dir.join(manifest_cache_file(true)).exists());
        assert_eq!(
            server.requests(),
            vec![
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                "/piston-meta.mojang.com/v1/packages/source-test.json",
                "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
            ]
        );
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn file_candidates_verify_before_commit_and_reuse_valid_cache() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = source_test_directory("file-cache");
        fs::create_dir_all(&directory).unwrap();
        let state = source_test_state(&directory.join("data"));
        let good = b"right!";
        let wrong = b"wrong!";
        let server = TestServer::new(&[
            ("/libraries.minecraft.net/fixtures/client.jar", 200, wrong),
            (
                "/bmclapi2.bangbang93.com/libraries/fixtures/client.jar",
                200,
                good,
            ),
            ("/libraries.minecraft.net/fixtures/rejected.jar", 200, wrong),
            (
                "/bmclapi2.bangbang93.com/libraries/fixtures/rejected.jar",
                200,
                wrong,
            ),
        ]);
        let resolver = server.resolver();
        let file = Download {
            path: directory.join("client.jar"),
            url: "https://libraries.minecraft.net/fixtures/client.jar".into(),
            sha1: format!("{:x}", Sha1::digest(good)),
            size: Some(6),
        };
        assert!(ensure_download_with_source_and_control_resolved(
            state.client().unwrap(),
            state.mirror_client().map(Some),
            &file,
            "auto",
            None,
            &resolver,
        )
        .await
        .unwrap());
        assert_eq!(fs::read(&file.path).unwrap(), good);
        assert!(!ensure_download_with_source_and_control_resolved(
            state.client().unwrap(),
            state.mirror_client().map(Some),
            &file,
            "auto",
            None,
            &resolver,
        )
        .await
        .unwrap());
        assert_eq!(server.requests().len(), 2);

        let rejected = Download {
            path: directory.join("rejected.jar"),
            url: "https://libraries.minecraft.net/fixtures/rejected.jar".into(),
            sha1: file.sha1.clone(),
            size: Some(6),
        };
        fs::write(&rejected.path, b"old!!!").unwrap();
        assert!(ensure_download_with_source_and_control_resolved(
            state.client().unwrap(),
            state.mirror_client().map(Some),
            &rejected,
            "bmclapi",
            None,
            &resolver,
        )
        .await
        .is_err());
        assert_eq!(fs::read(&rejected.path).unwrap(), b"old!!!");
        assert_eq!(
            server.requests(),
            vec![
                "/libraries.minecraft.net/fixtures/client.jar",
                "/bmclapi2.bangbang93.com/libraries/fixtures/client.jar",
                "/bmclapi2.bangbang93.com/libraries/fixtures/rejected.jar",
                "/libraries.minecraft.net/fixtures/rejected.jar",
            ]
        );
        let unhashed = Download {
            path: directory.join("unhashed.jar"),
            sha1: "invalid".into(),
            ..rejected
        };
        assert!(ensure_download_with_source_and_control_resolved(
            state.client().unwrap(),
            state.mirror_client().map(Some),
            &unhashed,
            "bmclapi",
            None,
            &resolver,
        )
        .await
        .is_err());
        assert_eq!(server.requests().len(), 4);
        drop(resolver);
        drop(server);
        drop(state);
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn mojang_rules_follow_last_matching_action_and_feature_flags() {
    assert!(rules_allow(None));
    assert!(!rules_allow(Some(
        &json!([{ "action":"allow", "os":{"name":"linux"} }])
    )));
    assert!(rules_allow(Some(
        &json!([{ "action":"allow" }, {"action":"disallow", "os":{"name":"osx"}}])
    )));
    assert!(!rules_allow(Some(
        &json!([{ "action":"allow", "features":{"is_demo_user":true} }])
    )));
    assert!(rules_allow(Some(
        &json!([{ "action":"allow", "features":{"is_demo_user":false} }])
    )));
}
fn legacy_wrapper_java(version: &str) -> Value {
    json!({
        "_launcherBaseId": "1.12.2",
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": [{"name": format!("net.minecraft:launchwrapper:{version}")}],
        "javaVersion": {"majorVersion": 8}
    })
}

fn java_fixture(major: u32, is_64bit: bool) -> JavaRuntime {
    JavaRuntime {
        path: format!("C:/java/{major}/{}/bin/java.exe", if is_64bit { "x64" } else { "x86" }),
        major,
        version: major.to_string(),
        is_64bit,
    }
}

#[test]
fn u0826_launchwrapper_forge_1_12_2_caps_at_8() {
    let mut metadata = legacy_wrapper_java("1.12");
    let c = java_constraint(&metadata, Some("forge"));
    assert_eq!(c.hard_max, Some(8));
    assert_eq!(c.min, 8);
    assert_eq!(java_constraint(&metadata, None).hard_max, Some(8));

    for version in ["1.13", "1.13.0", "1.20", "garbage"] {
        assert_eq!(java_constraint(&legacy_wrapper_java(version), Some("forge")).hard_max, None);
    }
    metadata["mainClass"] = json!("net.fabricmc.loader.impl.launch.knot.KnotClient");
    assert_eq!(java_constraint(&metadata, Some("fabric")).hard_max, None);

    metadata = legacy_wrapper_java("1.12");
    metadata["libraries"] = json!([{"name": "example:launchwrapper:1.12"}]);
    assert_eq!(java_constraint(&metadata, Some("forge")).hard_max, None);
    metadata["libraries"] = json!([]);
    assert_eq!(java_constraint(&metadata, Some("forge")).hard_max, None);

    // An explicit extension or classifier names the same artifact version.
    for version in ["1.12@jar", "1.12:client", "1.12:client@jar"] {
        assert_eq!(java_constraint(&legacy_wrapper_java(version), None).hard_max, Some(8), "{version}");
    }
    assert_eq!(java_constraint(&legacy_wrapper_java("1.13@jar"), None).hard_max, None);
}

#[test]
fn u0826_pick_java_rejects_too_new_for_launchwrapper() {
    let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
    let runtimes = [java_fixture(21, true), java_fixture(17, true), java_fixture(17, false)];
    let error = pick_java(&runtimes, &c).unwrap_err().to_string();
    assert!(error.contains("LaunchWrapper") && error.contains("Java 8"), "{error}");
    assert!(error.contains("17、21") && error.contains("自动准备 Java"), "{error}");
    assert_eq!(pick_java(&[java_fixture(8, true), runtimes[0].clone()], &c).unwrap().major, 8);
}

#[test]
fn u0826_explicit_java_above_hard_max_and_below_minimum_is_error() {
    let explicit = java_fixture(17, true);
    let compatible = java_fixture(8, true);
    let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
    let error = pick_configured_java(&[compatible, explicit.clone()], &explicit.path, &c)
        .unwrap_err().to_string();
    assert!(error.contains("Java 8") && error.contains("Java 17"), "{error}");
    assert!(error.contains("清空 Java 路径") && error.contains("LaunchWrapper"), "{error}");

    let modern = java_constraint(&json!({"javaVersion":{"majorVersion":21}}), None);
    let error = pick_configured_java(&[explicit.clone()], &explicit.path, &modern)
        .unwrap_err().to_string();
    assert!(error.contains("Java 21") && error.contains("Java 17"), "{error}");
    assert!(pick_configured_java(&[explicit], "C:/missing/java.exe", &c).is_err());
}

#[test]
fn c5_pinned_java_errors_name_the_setting_that_holds_the_pin() {
    let explicit = java_fixture(17, true);
    let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
    let error = pick_configured_java(&[explicit.clone()], &explicit.path, &c).unwrap_err().to_string();
    assert!(error.contains("使用旧版 LaunchWrapper 的版本需要"), "{error}");
    let instance = name_java_pin_source(error.clone(), true);
    assert!(instance.contains("请清空实例设置中的 Java 路径"), "{instance}");
    let global = name_java_pin_source(error, false);
    assert!(global.contains("“设置 › Java”中清空 Java 路径"), "{global}");
    let missing = pick_configured_java(&[], "C:/missing/java.exe", &c).unwrap_err().to_string();
    assert!(name_java_pin_source(missing, true).starts_with("实例设置中的 Java 路径无效"));
}

#[test]
fn a_java_that_does_not_fit_says_which_one_is_needed_and_where_it_is_set() {
    let seventeen = java_fixture(17, true);
    let old = java_constraint(&legacy_wrapper_java("1.8.9"), Some("forge"));
    let modern = java_constraint(&json!({"javaVersion":{"majorVersion":21}}), None);
    let shown = |error: JavaMismatch, pinned| {
        let error = crate::errors::expected(name_java_pin_source(error.to_string(), pinned));
        (error.code, serde_json::to_value(error.params).unwrap())
    };
    let runtimes = [seventeen.clone()];
    assert_eq!(shown(pick_java(&runtimes, &old).unwrap_err(), false),
        ("java.missing".into(), json!({"java":"8"})));
    assert_eq!(shown(pick_java(&[], &modern).unwrap_err(), false),
        ("java.missing".into(), json!({"java":"21+"})));
    for (pinned, wrong, invalid) in [
        (false, "java.wrongVersion", "java.pathInvalid"),
        (true, "java.instanceWrongVersion", "java.instancePathInvalid"),
    ] {
        assert_eq!(shown(pick_configured_java(&runtimes, &seventeen.path, &old).unwrap_err(), pinned),
            (wrong.into(), json!({"java":"8", "selected":"17"})));
        assert_eq!(shown(pick_configured_java(&[], "C:/missing/java.exe", &old).unwrap_err(), pinned),
            (invalid.into(), json!({})));
    }
}

#[test]
fn u0826_forge_preference_and_warning_do_not_block_a_pinned_runtime() {
    let metadata = json!({"_launcherBaseId":"1.18.2", "javaVersion":{"majorVersion":17}});
    let c = java_constraint(&metadata, Some("forge"));
    let high = java_fixture(21, true);
    let runtimes = [high.clone(), java_fixture(17, true)];
    assert_eq!(c.preferred_max, Some(17));
    assert_eq!(c.hard_max, None);
    assert_eq!(pick_java(&runtimes, &c).unwrap().major, 17);
    let explicit = pick_configured_java(&runtimes, &high.path, &c).unwrap();
    assert_eq!(explicit.major, 21);
    let warning = java_preference_warning(&explicit, &c).unwrap();
    assert!(warning.contains("Forge") && warning.contains("Java 17") && warning.contains("Java 21"));
    assert!(java_preference_warning(&runtimes[1], &c).is_none());
    assert_eq!(pick_java(&[high], &java_constraint(&metadata, None)).unwrap().major, 21);

    let overridden_min = json!({"_launcherBaseId":"1.18.2", "javaVersion":{"majorVersion":21}});
    let c = java_constraint(&overridden_min, Some("forge"));
    let picked = pick_java(&[java_fixture(21, true)], &c).unwrap();
    let warning = java_preference_warning(&picked, &c).unwrap();
    assert!(warning.contains("Java 17") && warning.contains("元数据至少要求 Java 21"), "{warning}");
}

#[test]
fn u0826_modern_neoforge_fabric_and_vanilla_remain_compatible() {
    let modern = json!({
        "_launcherBaseId":"1.21.1", "javaVersion":{"majorVersion":21},
        "libraries":[{"name":"net.neoforged:neoforge:21.1.42"}]
    });
    let c = java_constraint(&modern, Some("neoforge"));
    assert_eq!(c.preferred_max, Some(21));
    let runtimes = [java_fixture(25, true), java_fixture(21, true)];
    assert_eq!(pick_java(&runtimes, &c).unwrap().major, 21);

    let fabric = json!({"_launcherBaseId":"1.20.1", "javaVersion":{"majorVersion":17}});
    let c = java_constraint(&fabric, Some("fabric"));
    assert_eq!(c.preferred_max, None);
    assert_eq!(pick_java(&[java_fixture(21, true)], &c).unwrap().major, 21);
    assert!(java_preference_warning(&java_fixture(21, true), &c).is_none());

    // Managed-server metadata is official vanilla, and a newer Java stays valid.
    let server = json!({"id":"1.12.2", "javaVersion":{"majorVersion":8}});
    let c = java_constraint(&server, None);
    assert_eq!(c.hard_max, None);
    assert_eq!(c.preferred_max, None);
    assert_eq!(pick_java(&[java_fixture(17, true)], &c).unwrap().major, 17);
}

#[test]
fn u0826_soft_ranges_use_only_base_release_numbers() {
    for (release, expected) in [
        ("1.7.9", None),
        ("1.7.10", Some(8)),
        ("1.8", Some(8)),
        ("1.8.9", Some(8)),
        ("1.12.2", Some(8)),
        ("1.16", Some(8)),
        ("1.16.5", Some(8)),
        ("1.17.1", Some(16)),
        ("1.18", Some(17)),
        ("1.19.2", Some(17)),
        ("1.20", Some(17)),
        ("1.20.1", Some(17)),
        ("1.20.4", Some(17)),
        ("1.20.5", Some(21)),
        ("1.21.1", Some(21)),
        ("1.21.10", Some(21)),
        ("26.1", None),
        ("26.3", None),
        ("24w14a", None),
        ("1.20.5-pre1", None),
        ("1.20.5.1", None),
    ] {
        let metadata = json!({"id":"modded-id", "_launcherBaseId":release});
        assert_eq!(java_constraint(&metadata, Some("forge")).preferred_max, expected, "{release}");
        assert_eq!(java_constraint(&metadata, Some("neoforge")).preferred_max, expected, "{release}");
    }
}

#[test]
fn unavailable_preferred_java_uses_compatible_install_only_for_transport_failures() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let server = TestServer::new(&[]);
        let resolver = server.resolver();
        let index_error = fetch_bytes_candidates_resolved(
            &client, JAVA_RUNTIME_INDEX, 4096, "auto", &resolver, None, parse_json,
        ).await.unwrap_err();
        let dir = crate::staging::StagingDirectory::create(source_test_directory("java-fallback")).unwrap();
        let file = Download {
            path: dir.path().join("java.exe"),
            sha1: format!("{:x}", Sha1::digest(b"fixture")),
            size: None,
            url: "https://piston-data.mojang.com/fixture".into(),
        };
        let file_error = ensure_download_with_source_and_control_resolved(
            &client, Ok(Some(&client)), &file, "auto", None, &resolver,
        ).await.unwrap_err();
        let constraint = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
        let local = || pick_java(&[java_fixture(21, true)], &constraint);
        assert!(needs_official_install(&Config::default(), &local(), &constraint));
        let mut state = source_test_state(dir.path());
        state.fail_client("proxy.invalidCredentials");
        let proxy_error = java_runtime_index(&state, "java-runtime-gamma", "official", &identity_url)
            .await.unwrap_err();
        assert_eq!(proxy_error, "proxy.invalidCredentials");
        for error in [index_error, file_error, proxy_error] {
            let mut warning = String::new();
            let java = java_install_result(Err(error.clone()), local(), &constraint, |message| warning = message).unwrap();
            assert_eq!(java.major, 21);
            assert!(warning.contains("Java 17") && warning.contains("Java 21"));
            let missing = pick_java(&[java_fixture(8, true)], &constraint);
            assert_eq!(java_install_result(Err(error.clone()), missing, &constraint, |_| panic!()).unwrap_err(), error);
        }
        for error in [
            crate::downloads::CANCELLED,
            "元数据候选均失败：a：SHA-1 或文件大小校验失败；b：元数据请求失败：offline",
            "资源下载失败（java.exe）：a：下载服务返回错误：404；b：SHA-1 或文件大小校验失败",
            "资源下载失败（java.exe）：a：下载大小与版本元数据不一致",
            "资源下载失败（java.exe）：a：保存已校验文件失败：denied",
            "元数据候选均失败：a：版本元数据无效",
        ] {
            assert_eq!(java_install_result(Err(error.into()), local(), &constraint, |_| panic!()).unwrap_err(), error);
        }
    });
}

#[test]
fn game_java_skips_32_bit_even_at_the_required_major() {
    let c = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
    let runtimes = [java_fixture(17, false), java_fixture(21, true)];
    assert_eq!(pick_configured_java(&runtimes, "", &c).unwrap().major, 21);
    let missing = pick_configured_java(&runtimes[..1], "", &c);
    assert!(missing.is_err());
    assert!(needs_official_install(&Config::default(), &missing, &c));
}

#[test]
fn game_java_rejects_a_32_bit_pin_even_with_a_small_heap() {
    let c = java_constraint(&legacy_wrapper_java("1.12"), None);
    let runtimes = [java_fixture(8, false), java_fixture(8, true)];
    assert!(validate_java_heap(&runtimes[0], 1024).is_ok());
    let error = pick_configured_java(&runtimes, &runtimes[0].path, &c).unwrap_err().to_string();
    assert!(error.contains("64 位 Java") && error.contains("请清空 Java 路径"), "{error}");
    for instance_pin in [true, false] {
        let detail = name_java_pin_source(error.clone(), instance_pin);
        assert_eq!(crate::errors::expected(detail).code, "java.requires64Bit");
    }
}

#[test]
fn server_java_checks_the_chosen_heap_before_ranking() {
    let metadata = json!({"javaVersion":{"majorVersion":17}});
    let runtimes = [java_fixture(17, false), java_fixture(21, true)];
    for (heap, expected) in [(2048, 21), (1536, 17)] {
        let c = JavaConstraint { usage: JavaUse::Server(heap), ..java_constraint(&metadata, None) };
        let auto = pick_configured_java(&runtimes, "", &c).unwrap();
        assert_eq!(auto.major, expected, "{heap} MiB");
        assert!(validate_java_heap(&auto, heap).is_ok());
        let pinned = pick_configured_java(&runtimes, &runtimes[0].path, &c);
        assert_eq!(pinned.is_ok(), heap == 1536);
        let only = pick_configured_java(&runtimes[..1], "", &c);
        assert_eq!(needs_official_install(&Config::default(), &only, &c), heap == 2048);
    }
}

#[test]
fn manual_heap_prefers_same_major_64_bit_java_and_rejects_small_address_spaces() {
    let c = JavaConstraint { usage: JavaUse::Server(1536), ..java_constraint(&json!({}), None) };
    let runtimes = [java_fixture(8, false), java_fixture(8, true)];
    let auto = pick_configured_java(&runtimes, "", &c).unwrap();
    assert!(auto.is_64bit && validate_java_heap(&auto, 8192).is_ok());
    let pinned = pick_configured_java(&runtimes, &runtimes[0].path, &c).unwrap();
    let only = pick_configured_java(&runtimes[..1], "", &c).unwrap();
    for java in [pinned, only] {
        assert!(validate_java_heap(&java, 1536).is_ok());
        assert!(validate_java_heap(&java, 1537).is_err());
        let error = validate_java_heap(&java, 8192).unwrap_err();
        assert!(error.contains("32 位 Java") && error.contains("64 位 Java"), "{error}");
        let error = crate::errors::expected(error);
        assert_eq!(error.code, "java.heap32Bit");
        assert_eq!(error.params["limitMb"], 1536);
    }
}

#[test]
fn u0826_java_selection_prefers_required_then_lower_major_and_64bit_at_equal_major() {
    let vanilla = json!({"javaVersion":{"majorVersion":17}});
    let c = java_constraint(&vanilla, None);
    let runtimes = [
        java_fixture(21, false), java_fixture(25, true), java_fixture(7, true),
        java_fixture(21, true), java_fixture(22, true),
    ];
    let picked = pick_java(&runtimes, &c).unwrap();
    assert_eq!(picked.major, 21);
    assert!(picked.is_64bit);
    assert_eq!(pick_java(&[picked, java_fixture(17, true)], &c).unwrap().major, 17);
}

#[test]
fn u0826_auto_download_is_only_for_unpinned_non_exact_compatible_metadata() {
    let mut config = Config { java_auto_download: true, ..Config::default() };
    let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
    let too_new = [java_fixture(17, true)];
    assert!(needs_official_install(&config, &pick_java(&too_new, &c), &c));
    assert!(!needs_official_install(&config, &Ok(java_fixture(8, true)), &c));
    config.java_path = too_new[0].path.clone();
    assert!(!needs_official_install(&config, &pick_java(&too_new, &c), &c));
    config.java_path.clear();
    config.java_auto_download = false;
    assert!(!needs_official_install(&config, &pick_java(&too_new, &c), &c));

    config.java_auto_download = true;
    let mut invalid = legacy_wrapper_java("1.12");
    invalid["javaVersion"]["majorVersion"] = 17.into();
    let c = java_constraint(&invalid, Some("forge"));
    let selection = pick_java(&too_new, &c);
    let error = selection.as_ref().unwrap_err().to_string();
    assert!(error.contains("LaunchWrapper") && error.contains("17") && error.contains('8'), "{error}");
    assert!(!needs_official_install(&config, &selection, &c));
}

#[test]
fn java_probe_refuses_unrelated_filenames_before_building_the_command() {
    for path in ["bin/installer.exe", "bin/myjava.exe", "java.exe/setup.exe", "bin/java.exe.cmd"] {
        assert!(java_probe_command(Path::new(path)).is_none(), "{path}");
    }
    assert!(java_probe_command(&Path::new("bin").join(JAVA_EXECUTABLE)).is_some());
    #[cfg(windows)]
    {
        assert!(java_probe_command(Path::new("bin/JAVAW.EXE")).is_some());
        assert!(java_probe_command(Path::new("bin/java")).is_none());
    }
    #[cfg(not(windows))]
    assert!(java_probe_command(Path::new("bin/java.exe")).is_none());
}

#[test]
fn u0826_java_version_output_records_bitness() {
    let (_, major, is_64bit) = parse_java_version_output(
        "openjdk version \"21.0.8\" 2025-07-15\nOpenJDK 64-Bit Server VM",
    ).unwrap();
    assert_eq!(major, 21);
    assert!(is_64bit);
    let (_, major, is_64bit) = parse_java_version_output(
        "java version \"1.8.0_451\"\nJava HotSpot(TM) Client VM",
    ).unwrap();
    assert_eq!(major, 8);
    assert!(!is_64bit);
    let (_, _, is_64bit) = parse_java_version_output(
        "64-Bit license notice\nopenjdk version \"17.0.12\"\nOpenJDK Client VM",
    ).unwrap();
    assert!(!is_64bit);
    assert!(parse_java_version_output("not a Java VM").is_none());
}

#[test]
fn u0826_java_runtime_serializes_bitness_for_the_settings_ipc() {
    let value = serde_json::to_value(java_fixture(17, true)).unwrap();
    assert_eq!(value["is64bit"], true);
    assert!(value.get("is_64bit").is_none());
}

#[test]
fn maven_coordinates_and_java_versions_are_parsed() {
    assert_eq!(
        maven_path("org.lwjgl:lwjgl:3.3.3:natives-windows").unwrap(),
        "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"
    );
    assert_eq!(java_major("1.8.0_451"), Some(8));
    assert_eq!(java_major("21.0.8+9-LTS"), Some(21));
    assert!(maven_path("../../bad:name:1.0").is_err());
}
#[test]
fn arguments_preserve_spaces_as_single_process_argument() {
    let vars = HashMap::from([(
        "game_directory".into(),
        "C:\\Games\\Minecraft Worlds".into(),
    )]);
    let args = read_arguments(&json!(["--gameDir", "${game_directory}"]), &vars).unwrap();
    assert_eq!(args, vec!["--gameDir", "C:\\Games\\Minecraft Worlds"]);
    assert!(read_arguments(&json!(["${unknown}"]), &vars).is_err());
}

#[test]
fn inherited_java_requirement_only_increases_along_the_chain() {
    let base = json!({"id":"base", "javaVersion":{"majorVersion":21, "component":"java-runtime-delta"}});
    let runtimes = [java_fixture(8, true), java_fixture(21, true), java_fixture(25, true)];
    for version in [
        json!({"component":"jre-legacy"}),
        json!({"majorVersion":8, "component":"jre-legacy"}),
        json!({"majorVersion":21}),
        json!({"majorVersion":u64::MAX}),
    ] {
        let child = json!({"id":"pack", "javaVersion":version});
        let merged = merge_chain(vec![child, base.clone()], None).unwrap();
        assert_eq!(merged["javaVersion"], base["javaVersion"]);
        assert_eq!(pick_java(&runtimes, &java_constraint(&merged, None)).unwrap().major, 21);
    }
    let raised = json!({"id":"loader", "javaVersion":{"majorVersion":25}});
    let child = json!({"id":"pack", "javaVersion":{"majorVersion":17}});
    let merged = merge_chain(vec![child, raised, base], None).unwrap();
    assert!(merged["javaVersion"].get("component").is_none());
    assert_eq!(pick_java(&runtimes, &java_constraint(&merged, None)).unwrap().major, 25);
}

#[test]
fn child_loader_libraries_override_versions_but_preserve_native_classifiers_and_base_client() {
    let parent = json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[{"name":"org.ow2.asm:asm:9.2"},{"name":"org.lwjgl:lwjgl:3.3.3:natives-windows"}],"downloads":{"client":{"sha1":"official"}},"arguments":{"game":["--username","${auth_player_name}"],"jvm":["-cp","${classpath}"]}});
    let child = json!({"id":"fabric-test","inheritsFrom":"1.21.1","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"org.ow2.asm:asm:9.10.1"}],"downloads":{"client":{"sha1":"untrusted-override"}},"arguments":{"jvm":["-Dloader=true"],"game":["--extra"]}});
    let merged = merge_metadata(&parent, &child).unwrap();
    assert_eq!(merged["downloads"]["client"]["sha1"], "official");
    assert_eq!(
        merged["mainClass"],
        "net.fabricmc.loader.impl.launch.knot.KnotClient"
    );
    assert_eq!(merged["libraries"].as_array().unwrap().len(), 2);
    assert_eq!(merged["libraries"][0]["name"], "org.ow2.asm:asm:9.10.1");
    assert_eq!(
        merged["libraries"][1]["name"],
        "org.lwjgl:lwjgl:3.3.3:natives-windows"
    );
    assert_eq!(merged["arguments"]["jvm"].as_array().unwrap().len(), 3);
    assert_eq!(merged["arguments"]["game"].as_array().unwrap().len(), 3);
}

#[test]
fn legacy_forge_game_arguments_override_modern_parent_without_dropping_parent_jvm_arguments() {
    let parent = json!({"id":"base","arguments":{"game":["--username","${auth_player_name}"],"jvm":["-cp","${classpath}"]},"libraries":[]});
    let child = json!({"id":"forge-old","minecraftArguments":"--username ${auth_player_name} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker","libraries":[]});
    let merged = merge_metadata(&parent, &child).unwrap();
    assert!(merged["_launcherLegacyGameArguments"]
        .as_str()
        .unwrap()
        .contains("FMLTweaker"));
    assert_eq!(merged["arguments"]["jvm"], parent["arguments"]["jvm"]);
}

#[test]
fn recursive_inheritance_rejects_cycles_and_uses_official_base_jar() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(format!("inheritance-{}", uuid::Uuid::new_v4()));
    for (id, value) in [
        (
            "base",
            json!({"id":"base","mainClass":"net.minecraft.client.main.Main","libraries":[]}),
        ),
        (
            "loader",
            json!({"id":"loader","inheritsFrom":"base","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[]}),
        ),
        (
            "custom",
            json!({"id":"custom","inheritsFrom":"loader","libraries":[]}),
        ),
    ] {
        let path = safe_join(&root, &format!("versions/{id}/{id}.json")).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }
    let resolved = resolve_local_metadata(&root, "custom").unwrap();
    assert_eq!(resolved["_launcherClientId"], "base");
    assert_eq!(
        resolved["mainClass"],
        "net.fabricmc.loader.impl.launch.knot.KnotClient"
    );
    let path = safe_join(&root, "versions/base/base.json").unwrap();
    fs::write(path, br#"{"id":"base","inheritsFrom":"custom"}"#).unwrap();
    assert!(resolve_local_metadata(&root, "custom")
        .unwrap_err()
        .contains("循环"));
}

#[test]
fn direct_connect_uses_quickplay_when_available_and_keeps_process_arguments_separate() {
    let mut args = Vec::new();
    append_direct_connect(&mut args, &json!({}), "play.example.com:25566").unwrap();
    assert_eq!(
        args,
        vec!["--server", "play.example.com", "--port", "25566"]
    );
    let metadata = json!({"arguments":{"game":[{"rules":[{"features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}]}});
    let mut args = Vec::new();
    append_direct_connect(&mut args, &metadata, "[::1]:25565").unwrap();
    assert_eq!(args, vec!["--quickPlayMultiplayer", "[::1]:25565"]);
    for bad in [
        "host:0",
        "host\n--token",
        "--server",
        "https://host",
        "host:99999",
    ] {
        assert!(server_parts(bad).is_err());
    }
}

#[test]
fn resource_validation_detects_same_length_corruption() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("integrity-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("fixture.bin");
        fs::write(&path, b"trusted payload").unwrap();
        let file = Download {
            path: path.clone(),
            url: "https://libraries.minecraft.net/fixture.bin".into(),
            sha1: format!("{:x}", Sha1::digest(b"trusted payload")),
            size: Some(15),
        };
        assert!(file_valid(&file).await.unwrap());
        fs::write(&path, b"changed payload").unwrap();
        assert!(!file_valid(&file).await.unwrap());
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    });
}

#[test]
fn explicit_instances_and_version_isolation_use_different_game_directories() {
    let temp = crate::storage::to_process_path(
        &std::fs::canonicalize(std::env::temp_dir()).unwrap(),
    )
    .unwrap();
    let base = temp.join("launcher-isolation-test");
    let mut config = Config {
        game_directory: base.to_string_lossy().into_owned(),
        ..Config::default()
    };
    assert_eq!(
        game_directory(&config, "1.21.1", None).unwrap(),
        base.join("versions/1.21.1")
    );
    config.version_isolation = false;
    assert_eq!(game_directory(&config, "1.21.1", None).unwrap(), base);
    let instance = Instance {
        id: "id".into(),
        name: "test".into(),
        version_id: "1.21.1".into(),
        game_directory: base.join("instances/test").to_string_lossy().into_owned(),
        ..Instance::default()
    };
    assert_eq!(
        game_directory(&config, "1.21.1", Some(&instance)).unwrap(),
        base.join("instances/test")
    );
    assert!(game_directory(&config, "1.20.1", Some(&instance)).is_err());
}

#[test]
fn version_folder_instances_launch_from_their_stored_isolation_layout() {
    let temp = crate::storage::to_process_path(
        &std::fs::canonicalize(std::env::temp_dir()).unwrap(),
    )
    .unwrap();
    let base = temp.join("launcher-version-folder-instance-test");
    let mut config = Config {
        game_directory: base.to_string_lossy().into_owned(),
        game_proxy_mode: "system".into(),
        ..Config::default()
    };
    let isolated = Instance {
        id: "version-instance".into(),
        name: "Survival".into(),
        version_id: "1.21.1-Survival".into(),
        game_directory: base.join("versions/1.21.1-Survival").to_string_lossy().into_owned(),
        kind: "version".into(),
        isolated: true,
        game_folder: config.game_directory.clone(),
        game_proxy_mode: Some("off".into()),
        ..Instance::default()
    };
    assert_eq!(
        game_directory(&config, "1.21.1-Survival", Some(&isolated)).unwrap(),
        base.join("versions/1.21.1-Survival")
    );
    // The instance's own proxy setting wins over the global setting.
    assert!(launch_proxy_args(&config, Some(&isolated), &[]).unwrap().is_empty());
    let shared = Instance {
        game_directory: base.to_string_lossy().into_owned(),
        isolated: false,
        game_proxy_mode: None,
        ..isolated.clone()
    };
    assert_eq!(
        game_directory(&config, "1.21.1-Survival", Some(&shared)).unwrap(),
        base
    );
    config.version_isolation = false;
    assert_eq!(
        game_directory(&config, "1.21.1-Survival", Some(&shared)).unwrap(),
        base
    );
}

#[test]
fn a_version_only_backend_launch_resolves_the_matching_instance() {
    let config = Config {
        game_directory: "C:/Games/.minecraft".into(),
        ..Config::default()
    };
    let instance = Instance {
        id: "vx-1".into(),
        name: "Survival".into(),
        version_id: "1.21.1".into(),
        game_directory: "C:/Games/.minecraft/versions/1.21.1".into(),
        kind: "version".into(),
        game_folder: config.game_directory.clone(),
        isolated: true,
        ..Instance::default()
    };
    let mut data = Persisted { config, instances: vec![instance.clone()], ..Persisted::default() };
    assert_eq!(
        version_instance_for_launch(&data, "1.21.1").as_deref(),
        Some("vx-1")
    );
    data.instances[0].hidden = true;
    assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
    data.instances[0].hidden = false;
    data.instances[0].game_folder = "D:/Other/.minecraft".into();
    assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
    data.instances[0].game_folder = data.config.game_directory.clone();
    data.instances[0].kind = "managed".into();
    assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
}

#[test]
fn non_utf8_process_output_does_not_abort_log_collection() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let bytes = b"normal\r\ninvalid-\xff-log\nlast";
        let mut reader = BufReader::new(&bytes[..]);
        assert_eq!(
            next_process_line(&mut reader).await.unwrap().as_deref(),
            Some("normal")
        );
        assert_eq!(
            next_process_line(&mut reader).await.unwrap().as_deref(),
            Some("invalid-\u{fffd}-log")
        );
        assert_eq!(
            next_process_line(&mut reader).await.unwrap().as_deref(),
            Some("last")
        );
        assert_eq!(next_process_line(&mut reader).await.unwrap(), None);
    });
}

#[test]
#[ignore = "Downloads official metadata and a client JAR; run explicitly for network smoke testing"]
fn official_metadata_schema_and_real_download_smoke() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("network-smoke-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let state = LauncherState::test_fixture(
            directory.clone(),
            Persisted {
                config: Config {
                    game_directory: directory.join("game").to_string_lossy().into_owned(),
                    ..Config::default()
                },
                ..Persisted::default()
            },
            reqwest::Client::builder()
                .timeout(Duration::from_secs(180))
                .build()
                .unwrap(),
        );
        let list = manifest(&state).await.unwrap();
        let latest = list["latest"]["release"].as_str().unwrap();
        let root = directory.join("game");
        let metadata = official_metadata(&state, latest, &root).await.unwrap();
        let libraries = safe_join(&root, "libraries").unwrap();
        for library in metadata["libraries"].as_array().unwrap() {
            if !rules_allow(library.get("rules")) {
                continue;
            }
            let _ = library_download(&state, library, &libraries).await.unwrap();
            let _ = native_download(library, &libraries).unwrap();
        }
        let file = download_from(
            &metadata["downloads"]["client"],
            &root,
            Some(&format!("versions/{latest}/{latest}.jar")),
        )
        .unwrap();
        assert!(ensure_download_with_control(state.client().unwrap(), &file, None)
            .await
            .unwrap());
        assert!(file_valid(&file).await.unwrap());
        assert!(
            !ensure_download_with_control(state.client().unwrap(), &file, None)
                .await
                .unwrap(),
            "verified existing file should be reused"
        );
        eprintln!(
            "Network smoke verified Mojang {latest} metadata and {} bytes client SHA-1 at {}",
            fs::metadata(file.path).unwrap().len(),
            directory.display()
        );
    });
}

/// 3 MiB of bytes that differ by position, so a misplaced byte changes the hash.
fn u0266_bytes(size: usize) -> Vec<u8> {
    (0..size).map(|index| (index * 31 % 251) as u8).collect()
}

struct U0266 {
    directory: PathBuf,
    store: crate::part_store::PartStore,
    file: Download,
}

impl U0266 {
    fn new(label: &str, bytes: &[u8]) -> Self {
        let directory = source_test_directory(&format!("u0266-{label}"));
        fs::create_dir_all(directory.join("game")).unwrap();
        Self {
            store: crate::part_store::PartStore::new(directory.join(".launcher-temp").join("parts")),
            file: Download {
                path: directory.join("game").join("client.jar"),
                url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
                sha1: format!("{:x}", Sha1::digest(bytes)),
                size: Some(bytes.len() as u64),
            },
            directory,
        }
    }
    async fn run(&self, server: &RangeServer, policy: DownloadPolicy<'_>) -> Result<bool, String> {
        self.run_from(server, policy, "official").await
    }
    /// With "auto" or "bmclapi" both the official host and the mirror are
    /// candidates; the server sees which one from the path.
    async fn run_from(&self, server: &RangeServer, policy: DownloadPolicy<'_>, source: &str) -> Result<bool, String> {
        let client = crate::storage::test_client();
        let address = server.address.clone();
        let resolve = move |url: &str| TestServer::resolve(&address, url);
        ensure_download_with_policy(Ok(&client), Ok(Some(&client)), &self.file, source, policy, &resolve, None, false, Some(&self.store)).await
    }
    fn parts(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.store.root())
            .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }
    fn target_entries(&self) -> Vec<String> {
        fs::read_dir(self.directory.join("game")).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
    }
}

impl Drop for U0266 {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

const MIB: usize = 1024 * 1024;

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

#[test]
fn u0266_an_interrupted_download_resumes_from_its_offset_without_sending_bytes_twice() {
    let bytes = u0266_bytes(3 * MIB);
    let fixture = U0266::new("resume", &bytes);
    let server = RangeServer::new(vec![
        Scripted::ok(&bytes, "\"v1\"").cut(MIB),
        Scripted::partial(&bytes, MIB, "\"v1\""),
    ]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    assert_eq!(server.count(), 2);
    assert_eq!(server.header(0, "range"), None);
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(server.header(1, "if-range").as_deref(), Some("\"v1\""));
    assert_eq!(server.sent.load(Ordering::SeqCst), 3 * MIB, "every byte was sent once");
    assert_eq!(fixture.target_entries(), ["client.jar"], "no part beside the target");
    assert_eq!(crate::storage::left_behind(|| fixture.parts()), [""; 0], "the published part leaves nothing behind");
}

#[test]
fn u0266_a_server_that_ignores_range_restarts_the_part_cleanly() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("ignore-range", &bytes);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::ok(&bytes, "\"v1\"")]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes, "no byte appended twice");
}

#[test]
fn u0266_a_wrong_range_discards_the_part_and_the_next_attempt_starts_over() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("wrong-range", &bytes);
    let wrong = Scripted::partial(&bytes, 0, "\"v1\"")
        .with_headers(vec![("ETag", "\"v1\"".into()), ("Content-Range", format!("bytes 0-{}/{}", bytes.len() - 1, bytes.len()))]);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), wrong, Scripted::ok(&bytes, "\"v2\"")]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.count(), 3);
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(server.header(2, "range"), None, "the part was discarded, so the whole file is asked for");
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_changed_file_answers_if_range_with_the_whole_file() {
    let old = u0266_bytes(2 * MIB);
    let mut bytes = old.clone();
    bytes[0] ^= 0xff;
    let fixture = U0266::new("if-range", &bytes);
    // The first attempt got half of an older file; the server now has a new tag.
    let server = RangeServer::new(vec![Scripted::ok(&old, "\"old\"").cut(MIB), Scripted::ok(&bytes, "\"new\"")]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.header(1, "if-range").as_deref(), Some("\"old\""));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_corrupted_prefix_fails_the_check_and_one_full_download_follows() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("corrupt", &bytes);
    let server = RangeServer::new(vec![Scripted::partial(&bytes, MIB, "\"v1\""), Scripted::ok(&bytes, "\"v1\"")]);
    // A part from this server with one damaged byte, as a disk or another program might leave it.
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
    let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
    let origin = crate::part_store::Validator { origin: format!("http://{}", server.address), etag: Some("\"v1\"".into()), last_modified: None };
    part.restart(origin).unwrap();
    let mut kept = bytes[..MIB].to_vec();
    kept[10] ^= 1;
    part.append(&kept).unwrap();
    drop(part);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.count(), 2);
    assert_eq!(server.header(0, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(server.header(1, "range"), None);
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_cancelled_download_keeps_its_part_outside_the_target_and_resumes_next_time() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("cancel", &bytes);
    // One server for both runs: a resume goes back to the same origin.
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
    block_on(async {
        let control = crate::downloads::DownloadControl::default();
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        let download = fixture.run(&server, DownloadPolicy::Foreground(&control));
        tokio::pin!(download);
        let cancel = async {
            let part = fixture.store.root().join(format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len()));
            tokio::time::timeout(Duration::from_secs(5), async {
                while fs::metadata(&part).map_or(0, |meta| meta.len()) < MIB as u64 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            control.cancel(&task);
        };
        let (result, ()) = futures_util::future::join(download, cancel).await;
        assert!(result.unwrap_err().contains("任务已取消"));
    });
    assert_eq!(fixture.target_entries(), Vec::<String>::new(), "nothing beside the target");
    let parts = fixture.parts();
    assert!(parts.iter().any(|name| name.ends_with(".part")) && parts.iter().any(|name| name.ends_with(".json")), "{parts:?}");
    // A later run (a new task, or after a restart) continues from the recorded offset.
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_part_held_elsewhere_falls_back_to_a_whole_download() {
    let bytes = u0266_bytes(MIB + 10);
    let fixture = U0266::new("held", &bytes);
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
    let held = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    assert_eq!(server.header(0, "range"), None);
    // On disk, not only in memory: the held part and its folder are untouched.
    assert_eq!(fixture.parts(), [format!("sha1-{}-{}.lock", fixture.file.sha1, bytes.len()), format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len())]);
    assert_eq!(fs::metadata(fixture.store.root().join(format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len()))).unwrap().len(), 0);
    assert!(fixture.store.open(&key, bytes.len() as u64).unwrap().is_none(), "still held");
    drop(held);
}

#[test]
fn u0266_small_files_never_create_parts() {
    let bytes = u0266_bytes(MIB - 1);
    let fixture = U0266::new("small", &bytes);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(1000), Scripted::ok(&bytes, "\"v1\"")]);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.header(1, "range"), None, "a small file is fetched whole again");
    assert!(!fixture.store.root().exists(), "no parts folder for small files");
}

#[test]
fn u0266_a_stalled_transfer_fails_after_the_stall_limit_and_resumes() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("stall", &bytes);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
    let control = crate::downloads::DownloadControl::default();
    // Generous enough for a loaded machine, well below the server's 10 s hold.
    control.set_stall_limit(Duration::from_secs(2));
    let _task = control.begin("install", "fixture", "Fixture").unwrap();
    let started = std::time::Instant::now();
    assert!(block_on(fixture.run(&server, DownloadPolicy::Foreground(&control))).unwrap());
    assert!(started.elapsed() < Duration::from_secs(8), "the stall ended the attempt, not the server's release");
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_attempts_that_add_bytes_do_not_use_up_the_retry_budget() {
    let bytes = u0266_bytes(5 * MIB);
    let fixture = U0266::new("budget", &bytes);
    // Five interrupted attempts, each adding one MiB: more than the three a single source gets.
    let mut script = vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB)];
    for from in 1..5 {
        script.push(Scripted::partial(&bytes, from * MIB, "\"v1\"").cut(if from < 4 { MIB } else { usize::MAX }));
    }
    let server = RangeServer::new(script);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
    assert_eq!(server.count(), 5);
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

const OFFICIAL_PATH: &str = "/piston-data.mojang.com/";

#[test]
fn u0266_a_discarded_part_gets_one_fresh_fetch_from_the_same_source() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("discard-auto", &bytes);
    // A complete part that fails its check: discarded without a request.
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
    let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
    part.restart(crate::part_store::Validator::default()).unwrap();
    let mut damaged = bytes.clone();
    damaged[0] ^= 1;
    part.append(&damaged).unwrap();
    drop(part);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
    // "auto": official first, then the mirror, one attempt each.
    assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "auto")).unwrap());
    assert_eq!(server.count(), 1);
    assert!(server.header(0, ":path").unwrap().starts_with(OFFICIAL_PATH), "the official source fetched it again from zero");
    assert_eq!(server.header(0, "range"), None);
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_source_that_keeps_adding_bytes_leaves_a_try_for_the_fallback() {
    let bytes = u0266_bytes(16 * MIB);
    let fixture = U0266::new("reserve", &bytes);
    // "bmclapi": the mirror first, official as the fallback. The mirror adds one MiB per try.
    let mut script = vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB)];
    for from in 1..11 {
        script.push(Scripted::partial(&bytes, from * MIB, "\"v1\"").cut(MIB));
    }
    script.push(Scripted::partial(&bytes, 11 * MIB, "\"v1\""));
    let server = RangeServer::new(script);
    assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "bmclapi")).unwrap());
    assert_eq!(server.count(), 12);
    for index in 0..11 {
        assert!(!server.header(index, ":path").unwrap().starts_with(OFFICIAL_PATH), "try {index} went to the mirror");
    }
    assert!(server.header(11, ":path").unwrap().starts_with(OFFICIAL_PATH), "the last try was kept for official");
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_server_that_always_starts_over_uses_up_the_attempts() {
    let bytes = u0266_bytes(5 * MIB);
    let fixture = U0266::new("restarts", &bytes);
    // Every answer is a whole-file 200 cut a little further each time.
    let mut script: Vec<_> = (1..5).map(|mib| Scripted::ok(&bytes, "\"v1\"").cut(mib * MIB)).collect();
    script.push(Scripted::ok(&bytes, "\"v1\""));
    let server = RangeServer::new(script);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).is_err());
    // The first try is free (it started an empty part); the three restarts are charged.
    assert_eq!(server.count(), 4);
    assert!(!fixture.file.path.exists());
}

#[test]
fn u0266_parts_go_under_the_root_that_holds_the_target() {
    let game = Path::new("D:\\Games\\MC");
    let data = Path::new("C:\\Users\\x\\AppData\\Local\\dev.voxelight.launcher");
    let parts = |root: &Path| root.join(".launcher-temp").join("parts");
    assert_eq!(part_root_for(Some(game.to_path_buf()), data, &game.join("libraries").join("a.jar")), Some(parts(game)));
    assert_eq!(part_root_for(Some(game.to_path_buf()), data, &data.join("runtimes").join("java.exe")), Some(parts(data)));
    assert_eq!(part_root_for(None, data, &data.join("runtimes").join("java.exe")), Some(parts(data)));
    assert_eq!(part_root_for(Some(game.to_path_buf()), data, Path::new("E:\\elsewhere\\server.jar")), None);
    assert_eq!(part_root_for(Some(PathBuf::from("relative")), data, Path::new("relative\\a.jar")), None);
}

#[test]
fn u0266_the_launcher_picks_parts_through_the_canonical_game_root() {
    // The configured spelling differs from the canonical one (case); the
    // install builds its targets from the canonical root.
    let directory = source_test_directory("u0266-canonical");
    let game = directory.join("Game");
    fs::create_dir_all(&game).unwrap();
    let spelled = PathBuf::from(game.to_string_lossy().to_ascii_lowercase());
    let canonical = crate::storage::configured_game_root(&game).unwrap();
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = spelled.to_string_lossy().into_owned();
    let state = LauncherState::test_fixture(directory.join("profile"), data, crate::storage::test_client());
    let file = Download {
        path: canonical.join("libraries").join("big.jar"),
        url: "https://libraries.minecraft.net/big.jar".into(),
        sha1: "a".repeat(40),
        size: Some(2 * MIB as u64),
    };
    let store = part_store_for(&state, &file).expect("a large file under the game root resumes");
    assert_eq!(store.root(), canonical.join(".launcher-temp").join("parts"));
    assert!(part_store_for(&state, &Download { size: Some(1000), ..file.clone() }).is_none(), "small files do not");
    drop(state);
    let _ = fs::remove_dir_all(&directory);
}

/// Routes the mirror host to one server and every other host to another.
fn two_servers(official: &RangeServer, mirror: &RangeServer) -> impl Fn(&str) -> String + Sync {
    let (official, mirror) = (official.address.clone(), mirror.address.clone());
    move |url: &str| {
        let host = reqwest::Url::parse(url).unwrap().host_str().unwrap_or_default().to_owned();
        TestServer::resolve(if host == BMCLAPI_HOST { &mirror } else { &official }, url)
    }
}

async fn run_routed(fixture: &U0266, resolve: &(dyn Fn(&str) -> String + Sync), source: &str) -> Result<bool, String> {
    let client = crate::storage::test_client();
    ensure_download_with_policy(Ok(&client), Ok(Some(&client)), &fixture.file, source, DownloadPolicy::Uncapped, resolve, None, false, Some(&fixture.store)).await
}

#[test]
fn artifact_cooldown_survives_a_failed_download_and_allows_another_source() {
    for status in [429, 503] {
        let bytes = b"installer";
        let mut fixture = U0266::new("cooldown", bytes);
        fixture.file.size = None;
        let official = RangeServer::new(vec![
            Scripted::status(status).with_headers(vec![("Retry-After", "60".into())]),
            Scripted::ok(bytes, "\"official\""),
        ]);
        let mirror = RangeServer::new(vec![Scripted::ok(bytes, "\"mirror\"")]);
        let resolve = two_servers(&official, &mirror);
        block_on(async {
            let error = tokio::time::timeout(Duration::from_secs(3), run_routed(&fixture, &resolve, "official"))
                .await.unwrap().unwrap_err();
            assert!(error.contains(&status.to_string()), "{error}");
            let sidecar = format!("{}.sha1", fixture.file.url);
            let error = fetch_bytes_once(&crate::storage::test_client(), &sidecar, 1024, &resolve).await.unwrap_err();
            assert!(error.contains(&status.to_string()));
            assert!(tokio::time::timeout(Duration::from_secs(3), run_routed(&fixture, &resolve, "auto"))
                .await.unwrap().unwrap());
        });
        assert_eq!((official.count(), mirror.count()), (1, 1));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }
}

#[test]
fn artifact_cancellation_interrupts_a_shared_cooldown() {
    let fixture = U0266::new("cancel-cooldown", b"installer");
    let server = RangeServer::new(vec![
        Scripted::status(503).with_headers(vec![("Retry-After", "5".into())]),
        Scripted::ok(b"installer", "\"unexpected\""),
    ]);
    let origin = format!("http://{}", server.address);
    let control = crate::downloads::DownloadControl::default();
    let task = control.begin("install", "fixture", "Fixture").unwrap();
    block_on(async {
        let job = fixture.run(&server, DownloadPolicy::Foreground(&control));
        let cancel = async {
            while crate::request_pacing::cooldown(&origin).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            control.cancel(&task);
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), futures_util::future::join(job, cancel))
            .await.unwrap();
        assert!(result.unwrap_err().contains("任务已取消"));
    });
    assert_eq!(server.count(), 1);
}

#[test]
fn artifact_retries_wait_for_the_server_and_stop_on_permanent_failures() {
    // The larger file is received in parts.
    for size in [16, MIB] {
        let bytes = u0266_bytes(size);
        let fixture = U0266::new("short-cooldown", &bytes);
        let server = RangeServer::new(vec![
            Scripted::status(429).with_headers(vec![("Retry-After", "1".into())]),
            Scripted::ok(&bytes, "\"done\""),
        ]);
        let start = std::time::Instant::now();
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert!(start.elapsed() >= Duration::from_secs(1), "{size} bytes: {:?}", start.elapsed());
        assert_eq!(server.count(), 2);
    }

    for size in [16, MIB] {
        let bytes = u0266_bytes(size);
        let fixture = U0266::new("refused", &bytes);
        let server = RangeServer::new(vec![
            Scripted::status(404),
            Scripted::ok(&bytes, "\"unexpected\""),
        ]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap_err().contains("404"));
        assert_eq!(server.count(), 1);
    }
}

fn sidecar(fixture: &U0266) -> serde_json::Value {
    let name = format!("sha1-{}-{}.json", fixture.file.sha1, fixture.file.size.unwrap());
    serde_json::from_slice(&fs::read(fixture.store.root().join(name)).unwrap()).unwrap()
}

#[test]
fn u0266_a_later_source_never_throws_away_bytes_an_earlier_source_added() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("protect", &bytes);
    // "bmclapi": the mirror adds 1 MiB, then fails; official's one try is cut too.
    let mirror = RangeServer::new(vec![Scripted::ok(&bytes, "\"m\"").cut(MIB), Scripted::status(503)]);
    let official = RangeServer::new(vec![Scripted::ok(&bytes, "\"o\"").cut(MIB / 2)]);
    let resolve = two_servers(&official, &mirror);
    assert!(block_on(run_routed(&fixture, &resolve, "bmclapi")).is_err());
    assert_eq!(official.header(0, "range"), None);
    let record = sidecar(&fixture);
    assert_eq!(record["done"], MIB as u64, "official fetched in one go and left the mirror's bytes");
    assert_eq!(record["validator"]["origin"], format!("http://{}", mirror.address));
    // Next run: the mirror continues its own bytes.
    drop((mirror, official));
    let mirror = RangeServer::new(vec![Scripted::partial(&bytes, MIB, "\"m\"")]);
    let official = RangeServer::new(vec![]);
    let resolve = two_servers(&official, &mirror);
    // The new server listens elsewhere: point the kept bytes at it, as the same host would be.
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
    let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
    let mut kept = vec![0u8; 0];
    part.hash_prefix(|piece| kept.extend_from_slice(piece)).unwrap();
    part.restart(crate::part_store::Validator { origin: format!("http://{}", mirror.address), etag: Some("\"m\"".into()), last_modified: None }).unwrap();
    part.append(&kept).unwrap();
    drop(part);
    assert!(block_on(run_routed(&fixture, &resolve, "bmclapi")).unwrap());
    assert_eq!(mirror.header(0, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(mirror.header(0, "if-range").as_deref(), Some("\"m\""));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_bytes_left_by_another_source_in_an_earlier_run_still_restart_from_zero() {
    let bytes = u0266_bytes(2 * MIB);
    let fixture = U0266::new("foreign", &bytes);
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
    let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
    part.restart(crate::part_store::Validator { origin: "https://bmclapi2.bangbang93.com".into(), etag: Some("\"v1\"".into()), last_modified: None }).unwrap();
    part.append(&bytes[..MIB]).unwrap();
    drop(part);
    // "auto": official first. Its first try restarts the foreign part (not charged),
    // the second continues its own bytes.
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
    assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "auto")).unwrap());
    assert_eq!(server.count(), 2);
    assert!(server.header(0, ":path").unwrap().starts_with(OFFICIAL_PATH));
    assert!(server.header(1, ":path").unwrap().starts_with(OFFICIAL_PATH), "official kept its turn");
    assert_eq!(server.header(0, "range"), None);
    assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn c11_a_large_game_file_is_fetched_in_parallel_ranges_on_the_task_connections() {
    let bytes = u0266_bytes(32 * MIB);
    let fixture = U0266::new("segments", &bytes);
    let server = RangeServer::repeating(vec![Scripted::ranged(&bytes, "\"v1\"").accepting_ranges()]);
    let control = crate::downloads::DownloadControl::default();
    control.set_concurrency(4);
    assert!(block_on(fixture.run(&server, DownloadPolicy::Foreground(&control))).unwrap());
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    assert_eq!(server.count(), 4, "the first request and three segments");
    assert_eq!(control.connections().peak(), 4);
    assert_eq!(control.connections().in_use(), 0);
    assert_eq!(fixture.target_entries(), ["client.jar"], "no part beside the target");
    assert_eq!(crate::storage::left_behind(|| fixture.parts()), [""; 0]);
}

#[test]
fn c11_a_preview_or_a_download_without_a_task_is_never_split() {
    let bytes = u0266_bytes(32 * MIB);
    for (label, preview) in [("preview", true), ("no task", false)] {
        let fixture = U0266::new(&format!("unsplit-{label}"), &bytes);
        let server = RangeServer::repeating(vec![Scripted::ranged(&bytes, "\"v1\"").accepting_ranges()]);
        let control = crate::downloads::DownloadControl::default();
        let policy = if preview { DownloadPolicy::Preview(&control) } else { DownloadPolicy::Uncapped };
        assert!(block_on(fixture.run(&server, policy)).unwrap(), "{label}");
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes, "{label}");
        assert_eq!(server.count(), 1, "{label}: one stream");
        assert_eq!(control.connections().peak(), 0, "{label}: no task connection was taken");
    }
}

#[test]
fn c11_a_small_game_file_waits_for_a_task_connection() {
    // Below the part threshold the one-go download takes a permit too.
    let bytes = u0266_bytes(64 * 1024);
    let fixture = U0266::new("one-go-permit", &bytes);
    let server = RangeServer::repeating(vec![Scripted::ok(&bytes, "\"v1\"")]);
    let control = crate::downloads::DownloadControl::default();
    control.set_concurrency(1);
    let held = control.connections().try_acquire_spare().unwrap();
    block_on(async {
        let download = fixture.run(&server, DownloadPolicy::Foreground(&control));
        tokio::pin!(download);
        assert!(tokio::time::timeout(Duration::from_millis(300), &mut download).await.is_err(), "it waits for the held connection");
        assert_eq!(server.count(), 0, "nothing was sent while waiting");
        drop(held);
        assert!(download.await.unwrap());
    });
    assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
}

#[test]
fn u0266_a_rejected_strict_mirror_is_recorded_once() {
    let source = crate::storage::executable_source(include_str!("../verified_downloads.rs"));
    let (_, body) = source.split_once("async fn ensure_download_with_policy(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    assert_eq!(body.matches("record_loader_mirror_fallback(").count(), 1);
    let record = body.find("record_loader_mirror_fallback(").unwrap();
    let attempts = body.find("while attempt < attempts").unwrap();
    let loop_end = body[attempts..].find("\n        }\n").map(|end| attempts + end).unwrap();
    assert!(record > loop_end, "after the candidate's tries, not inside them");
}

#[test]
fn aurora_cancelled_client_copy_never_publishes_or_claims_the_jar() {
    let holder = crate::staging::StagingDirectory::create(source_test_directory("Aurora")).unwrap();
    let state = source_test_state(holder.path());
    let root = holder.path().join("game");
    let bytes = b"client";
    let client = Download {
        path: holder.path().join("client.jar"), url: String::new(),
        sha1: format!("{:x}", Sha1::digest(bytes)), size: Some(bytes.len() as u64),
    };
    fs::write(&client.path, bytes).unwrap();
    let state = std::sync::Arc::new(state);
    let task = state.control.begin("install", "Aurora", "Aurora").unwrap();
    let cancel = state.clone();
    crate::test_points::hook(&root.join("versions/Aurora/Aurora.jar"), "client-ready", move || {
        cancel.control.cancel(&task);
    });
    let result = tokio::runtime::Runtime::new().unwrap().block_on(
        prepare_client_alias(&state, &root, "Aurora", &client),
    );
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(!root.join("versions/Aurora/Aurora.jar").exists());
    assert!(state.snapshot().unwrap().owned_profiles.is_empty());
}

#[test]
fn aurora_cancel_during_private_client_reuse_stops_after_one_chunk() {
    let holder = crate::staging::StagingDirectory::create(source_test_directory("Aurora")).unwrap();
    let state = std::sync::Arc::new(source_test_state(holder.path()));
    let root = holder.path().join("game");
    let private = client_jar_path(&root, "Aurora", true).unwrap();
    fs::create_dir_all(private.parent().unwrap()).unwrap();
    fs::write(client_jar_path(&root, "Aurora", false).unwrap(), b"custom").unwrap();
    let bytes = vec![7u8; 384 * 1024];
    fs::write(&private, &bytes).unwrap();
    let client = Download {
        path: holder.path().join("client.jar"), url: String::new(),
        sha1: format!("{:x}", Sha1::digest(&bytes)), size: Some(bytes.len() as u64),
    };
    let task = state.control.begin("install", "Aurora", "Aurora").unwrap();
    let cancel = state.clone();
    crate::test_points::hook(&private, "sha1-chunk", move || cancel.control.cancel(&task));
    crate::test_points::hook(&private, "sha1-chunk", || panic!("read another client chunk after cancel"));
    let result = tokio::runtime::Runtime::new().unwrap().block_on(
        prepare_client_alias(&state, &root, "Aurora", &client),
    );
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(state.snapshot().unwrap().owned_profiles.is_empty());
}
