
use super::*;

#[test]
fn voxelight_data_directory_prefers_dedicated_override_and_never_uses_old_product_folder() {
    let local = PathBuf::from(r"C:\Users\Test\AppData\Local");
    let dedicated = PathBuf::from(r"D:\VoxelightData");
    let legacy = PathBuf::from(r"D:\LegacyData");
    assert_eq!(
        select_data_directory(
            Some(dedicated.clone()),
            Some(legacy.clone()),
            Some(local.clone())
        )
        .unwrap(),
        dedicated
    );
    assert_eq!(
        select_data_directory(None, Some(legacy.clone()), Some(local.clone())).unwrap(),
        legacy
    );
    assert_eq!(
        select_data_directory(None, None, Some(local.clone())).unwrap(),
        local.join("dev.voxelight.launcher")
    );
    assert!(select_data_directory(None, None, None).is_err());
}

#[test]
fn voxelight_storage_fallback_has_an_independent_product_directory() {
    let local = PathBuf::from(r"C:\Users\Test\AppData\Local");
    assert_eq!(
        select_fallback_data_directory(Some(local.clone())).unwrap(),
        local.join("dev.voxelight.launcher-fallback")
    );
    assert!(select_fallback_data_directory(None).is_err());
}

#[test]
fn voxelight_game_directory_prefers_dedicated_override() {
    assert_eq!(
        select_game_directory(
            Some("D:/VoxelightGame".into()),
            Some("D:/LegacyGame".into())
        )
        .as_deref(),
        Some("D:/VoxelightGame")
    );
    assert_eq!(
        select_game_directory(None, Some("D:/LegacyGame".into())).as_deref(),
        Some("D:/LegacyGame")
    );
    assert_eq!(select_game_directory(None, None), None);
}

#[test]
fn an_emptied_folder_goes_once_its_last_file_does_and_a_full_one_stays() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/storage-tests").join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let (emptied, full) = (root.path().join("emptied"), root.path().join("full"));
    for folder in [&emptied, &full] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("file"), b"x").unwrap();
    }
    let last = emptied.join("file");
    let leaving = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::remove_file(last).unwrap();
    });
    remove_emptied_dir(&emptied).unwrap();
    leaving.join().unwrap();
    assert!(!emptied.exists());
    assert!(remove_emptied_dir(&full).is_err());
    assert!(full.join("file").is_file());
}

#[test]
fn java_offline_uuid_matches_name_uuid_from_bytes() {
    assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
}
#[test]
fn paths_and_hosts_reject_traversal_and_windows_devices() {
    let root = Path::new("sandbox");
    for path in [
        "../escape",
        "/absolute",
        "C:/escape",
        "foo\\bar",
        "CON",
        "sub/NUL.txt",
        "foo/../bar",
    ] {
        assert!(safe_join(root, path).is_err(), "{path}");
    }
    assert!(safe_join(root, "libraries/org/lwjgl/3.3.3/test.jar").is_ok());
    assert!(trusted_url("https://libraries.minecraft.net/a.jar").is_ok());
    assert!(trusted_url("https://minecraft.net.evil.example/a.jar").is_err());
    assert!(trusted_url("http://libraries.minecraft.net/a.jar").is_err());
}

#[test]
fn relative_paths_and_process_paths_agree_on_windows_device_stems() {
    let root = Path::new("sandbox");
    #[cfg(windows)]
    let extended = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    for name in [
        "NuL .txt", "conIn$.jar", "CONOUT$.x.y", "COM¹.jar", "com²", "COM³ .jar",
        "Lpt¹", "lpt².cfg", "LPT³.jar", "prn  .zip",
    ] {
        assert!(validate_id(name).is_err(), "{name}");
        assert!(safe_join(root, &format!("mods/{name}")).is_err(), "{name}");
        assert!(safe_join(root, &format!("mods/{name}/file.jar")).is_err(), "{name}");
        #[cfg(windows)]
        assert!(to_process_path(&extended.join(name)).is_err(), "{name}");
    }
    for name in ["COM10.jar", "LPT0.cfg", "COM¹extra", "NULs.txt", ".CON", "mod .jar"] {
        assert!(safe_join(root, &format!("mods/{name}")).is_ok(), "{name}");
        #[cfg(windows)]
        assert!(to_process_path(&extended.join(name)).is_ok(), "{name}");
    }
}

#[test]
fn bmclapi_trust_is_limited_to_the_exact_mirror_host() {
    assert!(
        trusted_url("https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json").is_ok()
    );
    assert!(trusted_url("https://bangbang93.com/mc/game/version_manifest_v2.json").is_err());
    assert!(trusted_url(
        "https://evil.bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json"
    )
    .is_err());
    assert!(trusted_url(
        "https://bmclapi2.bangbang93.com.evil.example/mc/game/version_manifest_v2.json"
    )
    .is_err());
    assert!(
        trusted_url("http://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json").is_err()
    );
    assert!(trusted_url(
        "https://user@bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json"
    )
    .is_err());
    assert!(trusted_url(
        "https://bmclapi2.bangbang93.com:444/mc/game/version_manifest_v2.json"
    )
    .is_err());
}

#[test]
fn official_clients_cannot_be_redirected_to_the_mirror() {
    let official = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
    let mirror = "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json";
    assert!(trusted_client_redirect(official, official).is_ok());
    assert!(trusted_client_redirect(mirror, official).is_err());
    assert!(trusted_client_redirect(mirror, mirror).is_ok());
    assert!(trusted_client_redirect(official, mirror).is_ok());
    assert!(trusted_client_redirect("https://evil.example/file", official).is_err());
}

const PROFILE_CHILD_KIND: &str = "VOXELIGHT_H04_TEST_CHILD_KIND";
const PROFILE_CHILD_ROOT: &str = "VOXELIGHT_H04_TEST_CHILD_ROOT";
const PROFILE_CHILD_TEST: &str = "storage::tests::profile_storage_child";

fn profile_process_fixture() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("core-tests")
        .join(format!("profile-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}

struct ChildFixture(std::process::Child);
impl Drop for ChildFixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn profile_child(root: &Path, kind: &str) -> ChildFixture {
    use std::process::{Command, Stdio};
    let out = fs::File::create(root.join(format!("{kind}.stdout"))).unwrap();
    let err = fs::File::create(root.join(format!("{kind}.stderr"))).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", PROFILE_CHILD_TEST, "--nocapture"])
        .env(PROFILE_CHILD_KIND, kind)
        .env(PROFILE_CHILD_ROOT, root)
        .env("VOXELIGHT_LAUNCHER_GAME_DIR", root.join("isolated-game"))
        .env_remove("MINECRAFT_LAUNCHER_GAME_DIR")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .unwrap();
    ChildFixture(child)
}

fn wait_until(mut ready: impl FnMut() -> bool, note: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(12);
    while !ready() {
        assert!(
            std::time::Instant::now() < end,
            "timeout waiting for {note}"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn child_finished(child: &mut ChildFixture) {
    wait_until(
        || child.0.try_wait().unwrap().is_some(),
        "profile test process exit",
    );
    assert!(child.0.wait().unwrap().success());
}

/// This test is only active when the parent explicitly launches it for one disposable profile.
#[test]
fn profile_storage_child() {
    let Ok(mission) = std::env::var(PROFILE_CHILD_KIND) else {
        return;
    };
    let root = PathBuf::from(std::env::var_os(PROFILE_CHILD_ROOT).unwrap());
    let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("core-tests");
    assert!(root.starts_with(expected));
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("profile-"));
    let profile = root.join("primary");
    let file = profile.join("state.json");
    match mission.as_str() {
        "hold" => {
            let state = LauncherState::load_from(profile).unwrap();
            fs::write(root.join("holder-ready"), b"ready").unwrap();
            wait_until(|| root.join("hold-release").exists(), "first write release");
            state
                .update(|row| {
                    row.config.max_memory_mb = 16384;
                    Ok(())
                })
                .unwrap();
            fs::write(root.join("holder-written"), b"written").unwrap();
            wait_until(|| root.join("hold-stop").exists(), "holder stop");
        }
        "contender" => {
            let opened =
                LauncherState::load_with_fallback(Ok(profile), || Ok(root.join("fallback")));
            let report = match opened {
                Ok(state) => {
                    // Old launcher takes a whole-state snapshot before holder commits.
                    fs::write(root.join("contender-result"), b"opened").unwrap();
                    wait_until(
                        || root.join("contender-release").exists(),
                        "contender release",
                    );
                    state
                        .update(|row| {
                            row.config.language = "en-US".into();
                            Ok(())
                        })
                        .map(|_| "written".to_owned())
                }
                Err(error) => Ok(error.to_string()),
            };
            fs::write(root.join("contender-result"), report.unwrap()).unwrap();
        }
        "reload" => {
            let state = LauncherState::load_from(profile).unwrap();
            assert_eq!(state.snapshot().unwrap().config.max_memory_mb, 16384);
            fs::write(root.join("reloaded"), b"yes").unwrap();
        }
        "watch" => {
            let state = LauncherState::load_from(profile).unwrap();
            assert_eq!(state.snapshot().unwrap().config.max_memory_mb, 4096);
            fs::write(root.join("watch-ready"), b"ready").unwrap();
            wait_until(|| root.join("watch-release").exists(), "test state edit");
            let result = state.update(|row| {
                row.config.language = "en-US".into();
                Ok(())
            });
            let bridge_result = result
                .map(|_| "written".to_owned())
                .unwrap_or_else(|reason| crate::errors::expected(reason).code);
            fs::write(root.join("watch-result"), bridge_result).unwrap();
        }
        "external-later" | "external-legacy" => {
            let mut json: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            json["config"]["maxMemoryMb"] = Value::from(16384);
            if mission == "external-later" {
                json["writeGeneration"] =
                    Value::from(json["writeGeneration"].as_u64().unwrap_or(0) + 1);
            }
            // Simulate only a cooperative test editor of the owned fixture. Never use a user profile.
            let temp = profile.join("simulated-editor.tmp");
            fs::write(&temp, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
            fs::rename(temp, file).unwrap();
        }
        _ => panic!("unknown profile test child"),
    }
}

#[test]
fn profile_lock_prevents_a_second_process_resetting_16384_to_4096_or_creating_fallback() {
    let root = profile_process_fixture();
    let file = root.join("primary/state.json");
    let mut holder = profile_child(&root, "hold");
    wait_until(|| root.join("holder-ready").exists(), "holder startup");
    let mut contender = profile_child(&root, "contender");
    wait_until(
        || root.join("contender-result").exists(),
        "contender decision",
    );
    let first_decision = fs::read_to_string(root.join("contender-result")).unwrap();
    fs::write(root.join("hold-release"), b"yes").unwrap();
    wait_until(
        || root.join("holder-written").exists(),
        "holder durable update",
    );
    fs::write(root.join("contender-release"), b"yes").unwrap();
    child_finished(&mut contender);
    let disk: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    fs::write(root.join("hold-stop"), b"yes").unwrap();
    child_finished(&mut holder);
    assert_eq!(
        disk["config"]["maxMemoryMb"], 16384,
        "second process overwrote persisted settings"
    );
    assert!(
        !root.join("fallback").exists(),
        "profile lock wrongly triggered fallback"
    );
    assert!(
        first_decision.contains("Profile in use"),
        "{first_decision}"
    );
    let mut reloaded = profile_child(&root, "reload");
    child_finished(&mut reloaded);
    assert!(root.join("reloaded").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn profile_stamp_rejects_newer_revision_and_legacy_same_generation_writes() {
    for mutation in ["external-later", "external-legacy"] {
        let root = profile_process_fixture();
        let mut watcher = profile_child(&root, "watch");
        wait_until(|| root.join("watch-ready").exists(), "stale-writer startup");
        let mut editor = profile_child(&root, mutation);
        child_finished(&mut editor);
        let expected = fs::read(root.join("primary/state.json")).unwrap();
        fs::write(root.join("watch-release"), b"yes").unwrap();
        child_finished(&mut watcher);
        assert_eq!(
            fs::read(root.join("primary/state.json")).unwrap(),
            expected,
            "{mutation}: stale launcher overwrote the other process"
        );
        assert_eq!(
            fs::read_to_string(root.join("watch-result")).unwrap(),
            "storage.stateChanged"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

fn bom_state_fixture() -> (crate::instances::StagingDirectory, Vec<u8>, Vec<u8>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(format!("profile-bom-{}", uuid::Uuid::new_v4()));
    let root = crate::instances::StagingDirectory::create(path).unwrap();
    let primary = root.path().join("primary");
    fs::create_dir(&primary).unwrap();
    let mut value = serde_json::to_value(Persisted::default()).unwrap();
    value["writeGeneration"] = Value::from(7);
    let body = serde_json::to_vec(&value).unwrap();
    let with_bom = [b"\xEF\xBB\xBF".as_slice(), &body].concat();
    fs::write(primary.join(STATE_FILE), &with_bom).unwrap();
    (root, body, with_bom)
}

#[test]
fn state_json_with_utf8_bom_loads_as_primary() {
    let (root, _, with_bom) = bom_state_fixture();
    let primary = root.path().join("primary");
    let fallback = root.path().join("fallback");
    let file = primary.join(STATE_FILE);
    let state = LauncherState::load_with_fallback(Ok(primary.clone()), || Ok(fallback.clone()))
        .unwrap();
    assert_eq!(state.data_dir, primary);
    assert!(state.storage_status().recovery.is_none());
    assert!(!fallback.exists());
    assert_eq!(
        fs::read(&file).unwrap(),
        with_bom,
        "loading should not rewrite a BOM"
    );
    state
        .update(|data| {
            data.config.theme = "dark".into();
            Ok(())
        })
        .unwrap();
    let bytes = fs::read(&file).unwrap();
    assert_eq!(bytes[0], b'{');
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["config"]["theme"], "dark");
    assert_eq!(saved["writeGeneration"], 8);
}

#[test]
fn recorded_retries_require_the_original_game_folder_after_restart() {
    use crate::downloads::{ResourceRequest, ResourceSource, ResourceTarget, RetryRequest};
    let (root, _, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let first = root.path().join("first");
    let other = root.path().join("other");
    fs::create_dir(&first).unwrap();
    let set_folder = |state: &LauncherState, folder: &Path| {
        state.update(|data| {
            data.config.game_directory = folder.display().to_string();
            Ok(())
        }).unwrap();
    };
    let state = LauncherState::load_from(primary.clone()).unwrap();
    set_folder(&state, &first);
    let resource = |target| RetryRequest::Resource { request: ResourceRequest {
        source: ResourceSource::Modrinth, project_id: "AANobbMI".into(), resource_type: "mod".into(), target,
    }};
    let existing = |instance_id| resource(ResourceTarget::Existing {
        version_id: "1.20.1".into(), instance_id, file_id: None, resource_version_id: Some("abc".into()),
    });
    let requests = [
        RetryRequest::ModrinthModpack { project_id: "1KVo5zza".into(), modpack_version_id: "abc".into(), name: None, include_optional: false },
        RetryRequest::CurseforgeModpack { project_id: "90210".into(), file_id: 42, name: None, include_optional: true },
        RetryRequest::Install { version_id: "1.20.1".into() },
        RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "latest".into() },
        existing(None),
        resource(ResourceTarget::Create {
            game_version: "1.20.1".into(), loader: "fabric".into(), loader_version: None,
            name: "Pack".into(), file_id: None, resource_version_id: None,
        }),
    ];
    let mut ids = Vec::new();
    for request in requests {
        let id = state.control.begin_recorded("fixture", "target", "Retry", None, request.clone()).unwrap();
        if let RetryRequest::Loader { loader, game_version, .. } = request {
            state.control.set_retry(&id, Some(RetryRequest::Loader { loader, game_version, loader_version: "0.15.11".into() }));
        }
        state.control.finish(&id, Some("failed"));
        ids.push(id);
    }
    let instance = state.control.begin_recorded("resource", "target", "Retry", None, existing(None)).unwrap();
    state.control.set_retry(&instance, Some(existing(Some("registered".into()))));
    state.control.finish(&instance, Some("failed"));
    drop(state);
    let state = LauncherState::load_from(primary).unwrap();
    set_folder(&state, &other);
    for id in &ids {
        let error = crate::errors::expected(state.control.queue_retry(id).unwrap_err());
        assert_eq!(error.code, "download.retryOtherFolder");
        assert_eq!(Path::new(error.params["path"].as_str().unwrap()), first);
    }
    let retried = state.control.queue_failed_retries().unwrap();
    assert_eq!((retried.skipped, retried.queued.len()), (ids.len(), 1));
    assert_eq!(retried.queued[0].1, existing(Some("registered".into())));
    assert!(!other.exists());
    set_folder(&state, &first.join("."));
    for id in ids {
        state.control.queue_retry(&id).unwrap();
    }
}

#[test]
fn recorded_retry_checks_the_folder_again_before_work() {
    let (root, _, _) = bom_state_fixture();
    let state = LauncherState::load_from(root.path().join("primary")).unwrap();
    let switch = |name: &str| state.update(|data| {
        data.config.game_directory = root.path().join(name).display().to_string();
        Ok(())
    }).unwrap();
    switch("original");
    let request = crate::downloads::RetryRequest::Install { version_id: "1.20.1".into() };
    let id = state.control.enqueue_recorded("install", "1.20.1", "Install", request).unwrap();
    state.control.finish(&id, Some("failed"));
    let (retry, _) = state.control.queue_retry(&id).unwrap();
    switch("other");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        state.control.run_queued::<(), _, _>(&state.operation, &retry, || async {
            panic!("installation started in another folder");
        }).await;
    });
    let row = state.control.list().into_iter().find(|job| job.id == retry).unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(crate::errors::expected(row.error.unwrap()).code, "download.retryOtherFolder");
    // The row names its reason by code and parameters, for every language.
    let shown = serde_json::to_value(state.control.snapshot()).unwrap();
    let shown = shown["tasks"].as_array().unwrap().iter().find(|job| job["id"] == retry.as_str()).unwrap();
    assert_eq!(shown["cause"]["code"], "download.retryOtherFolder");
    assert!(shown["cause"]["params"]["path"].is_string());
    assert!(state.control.is_idle());
}

#[test]
fn interrupted_reset_recovers_before_both_proxy_clients_are_built() {
    let (root, _, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let mut data = Persisted::default();
    data.config.proxy_mode = "custom".into();
    data.config.proxy_scheme = "http".into();
    data.config.proxy_host = "127.0.0.1".into();
    data.config.proxy_port = 8080;
    let proxy = crate::network::Settings::from_config(&data.config).unwrap();
    let key = proxy.endpoint().unwrap().credential_key();
    let secrets = primary.join("secrets");
    fs::create_dir(&secrets).unwrap();
    fs::write(secrets.join("old"), b"discard").unwrap();
    let discarded = crate::secrets::SetAside::take(&primary, &Default::default()).unwrap().unwrap();
    data.discarded_secret_folders.insert(discarded.name());
    fs::write(primary.join(STATE_FILE), serde_json::to_vec(&data).unwrap()).unwrap();
    // An invalid record distinguishes a client that saw the recovered file from an anonymous one.
    crate::secrets::save_service_secret(&primary, &key, "invalid").unwrap();
    let _pending = crate::secrets::SetAside::take(&primary, &Default::default()).unwrap().unwrap();
    let state = LauncherState::load_from(primary.clone()).unwrap();
    assert_eq!(state.client().err().as_deref(), Some("proxy.invalidCredentials"));
    assert_eq!(state.mirror_client().err().as_deref(), Some("proxy.invalidCredentials"));
    assert!(!primary.join(discarded.name()).exists());
    assert!(!secrets.join("old").exists());
    drop(state);
    assert!(LauncherState::load_from(primary).unwrap().snapshot().unwrap().discarded_secret_folders.is_empty());
}

#[test]
fn update_channel_migrates_legacy_stable_once_and_preserves_other_choices() {
    for (old, expected) in [("stable", "auto"), ("beta", "beta"), ("nightly", "nightly")] {
        let (root, _, _) = bom_state_fixture();
        let primary = root.path().join("primary");
        let file = primary.join(STATE_FILE);
        let raw = serde_json::json!({"schemaVersion": 2, "config": {"updateChannel": old}});
        fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
        let state = LauncherState::load_from(primary.clone()).unwrap();
        assert_eq!(state.snapshot().unwrap().config.update_channel, expected, "{old}");
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["config"]["updateChannel"], expected);
        state.update(|data| {
            data.config.update_channel = "stable".into();
            Ok(())
        }).unwrap();
        drop(state);
        let reopened = LauncherState::load_from(primary).unwrap();
        assert_eq!(reopened.snapshot().unwrap().config.update_channel, "stable", "{old}");
    }
}

#[test]
fn memory_mode_moves_the_untouched_legacy_default_to_automatic_once() {
    // Before automatic memory, configs had no mode and were read as manual
    // with the old 4096 MB default, which nobody chose. A manual value or
    // minimum someone set stays as it is.
    let cases = [
        (serde_json::json!({}), "auto"),
        (serde_json::json!({"maxMemoryMb": 4096}), "auto"),
        (serde_json::json!({"maxMemoryMb": 4096, "memoryMode": "manual"}), "auto"),
        (serde_json::json!({"maxMemoryMb": 4096, "memoryMode": "manual", "minMemoryMb": null}), "auto"),
        (serde_json::json!({"maxMemoryMb": 6144, "memoryMode": "manual"}), "manual"),
        (serde_json::json!({"maxMemoryMb": 4096, "memoryMode": "manual", "minMemoryMb": 1024}), "manual"),
        (serde_json::json!({"maxMemoryMb": 4096, "memoryMode": "auto"}), "auto"),
    ];
    for (config, expected) in cases {
        let (root, _, _) = bom_state_fixture();
        let primary = root.path().join("primary");
        let file = primary.join(STATE_FILE);
        let raw = serde_json::json!({"schemaVersion": 2, "config": config.clone()});
        fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
        let state = LauncherState::load_from(primary.clone()).unwrap();
        assert_eq!(state.snapshot().unwrap().config.memory_mode, expected, "{config}");
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["config"]["memoryMode"], expected, "{config}");
        // Choosing manual 4096 afterwards is a real choice and survives a restart.
        state.update(|data| {
            data.config.memory_mode = "manual".into();
            data.config.max_memory_mb = 4096;
            Ok(())
        }).unwrap();
        drop(state);
        let reopened = LauncherState::load_from(primary).unwrap();
        assert_eq!(reopened.snapshot().unwrap().config.memory_mode, "manual", "{config}");
    }
}

#[test]
fn the_saved_download_concurrency_limits_connections_from_startup() {
    let (root, _, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let mut value = serde_json::to_value(Persisted::default()).unwrap();
    value["config"]["downloadConcurrency"] = Value::from(3);
    fs::write(primary.join(STATE_FILE), serde_json::to_vec(&value).unwrap()).unwrap();
    let state = LauncherState::load_from(primary).unwrap();
    assert_eq!(state.snapshot().unwrap().config.download_concurrency, 3);
    assert_eq!(state.control.connections().limit(), 3);
}

#[test]
fn state_json_bom_changes_are_still_raw_byte_conflicts() {
    let (root, body, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let file = primary.join(STATE_FILE);
    let state = LauncherState::load_from(primary).unwrap();
    fs::write(&file, &body).unwrap();
    let error = state
        .update(|data| {
            data.config.theme = "dark".into();
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error, crate::errors::STORAGE_STATE_CHANGED);
    assert_eq!(fs::read(&file).unwrap(), body);
}

#[test]
fn state_json_bom_does_not_hide_truncation_or_strip_another_bom() {
    let (root, body, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let file = primary.join(STATE_FILE);
    let bom = b"\xEF\xBB\xBF";
    for prefix in [b"\xEF\xBB\xBF\xEF\xBB\xBF".as_slice(), b" \xEF\xBB\xBF"] {
        fs::write(&file, [prefix, &body].concat()).unwrap();
        assert!(matches!(
            state_contents(&primary),
            Err(ProfileLoadError::Corrupt(_))
        ));
    }
    fs::write(&file, [bom.as_slice(), b"{"].concat()).unwrap();
    assert!(matches!(
        state_contents(&primary),
        Err(ProfileLoadError::Corrupt(_))
    ));
}

#[test]
fn corrupt_and_newer_primary_report_protected_state_and_actual_fallback() {
    for (bytes, reason) in [
        (b"{".as_slice(), "corrupt"),
        (br#"{"schemaVersion":999}"#.as_slice(), "newerSchema"),
    ] {
        let root = profile_process_fixture();
        let primary = root.join("primary");
        let fallback = root.join("fallback");
        fs::create_dir(&primary).unwrap();
        fs::write(primary.join("state.json"), bytes).unwrap();
        let state =
            LauncherState::load_with_fallback(Ok(primary.clone()), || Ok(fallback.clone()))
                .unwrap();
        let metadata = serde_json::to_value(state.storage_status()).unwrap();
        assert_eq!(metadata["activeDirectory"], fallback.display().to_string());
        assert_eq!(metadata["recovery"]["reason"], reason);
        assert_eq!(
            metadata["recovery"]["primaryDirectory"],
            primary.display().to_string()
        );
        assert_eq!(
            metadata["recovery"]["primaryStatePath"],
            primary.join("state.json").display().to_string()
        );
        assert_eq!(metadata["recovery"]["primaryStateRetained"], true);
        assert_eq!(fs::read(primary.join("state.json")).unwrap(), bytes);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn default_primary_without_state_uses_its_own_directory_and_alias_is_locked() {
    let root = profile_process_fixture();
    let primary = root.join("primary");
    let initial = LauncherState::load_with_fallback(Ok(primary.clone()), || {
        unreachable!("fresh primary must not fallback")
    })
    .unwrap();
    let alias = primary.join("..").join("primary");
    let second = LauncherState::load_with_fallback(Ok(alias), || {
        unreachable!("locked alias must not fallback")
    });
    assert!(matches!(second, Err(ProfileLoadError::InUse(_))));
    assert_eq!(
        initial.storage_status().active_directory,
        primary.display().to_string()
    );
    drop(initial);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_corrupt_override_does_not_attempt_normal_fallback() {
    let root = profile_process_fixture();
    let primary = root.join("explicit");
    fs::create_dir(&primary).unwrap();
    fs::write(primary.join("state.json"), b"{").unwrap();
    let result =
        LauncherState::load_selected(Some(primary.clone()), Ok(root.join("normal")), || {
            panic!("explicit profile selection touched the normal fallback")
        });
    assert!(matches!(result, Err(ProfileLoadError::Corrupt(_))));
    assert_eq!(fs::read(primary.join("state.json")).unwrap(), b"{");
    assert!(!root.join("normal").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn profile_save_preserves_additive_fields_without_resurrecting_removed_records() {
    let root = profile_process_fixture();
    let primary = root.join("primary");
    fs::create_dir(&primary).unwrap();
    let file = primary.join("state.json");
    fs::write(
        &file,
        br#"{
            "schemaVersion":1, "unrecognizedRootSetting":{"example":true},
            "config":{"unrecognizedConfigSetting":{"kept":true}},
            "accounts":[{"id":"fixture","unrecognizedAccountField":"do not carry removed records"}]
        }"#,
    )
    .unwrap();
    let state = LauncherState::load_from(primary).unwrap();
    state
        .update(|data| {
            data.accounts.clear();
            data.config.theme = "dark".into();
            Ok(())
        })
        .unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved["unrecognizedRootSetting"]["example"], true);
    assert_eq!(saved["config"]["unrecognizedConfigSetting"]["kept"], true);
    assert_eq!(saved["config"]["theme"], "dark");
    assert_eq!(saved["accounts"], serde_json::json!([]));
    assert_eq!(saved["writeGeneration"], 2);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn atomic_state_replace_preserves_existing_target_on_windows() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("core-tests")
        .join(format!("state-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&directory).unwrap();
    let state =
        LauncherState::test_fixture(directory.clone(), Persisted::default(), test_client());
    state.save().unwrap();
    state
        .update(|data| {
            data.config.max_memory_mb = 8192;
            Ok(())
        })
        .unwrap();
    let saved: Persisted =
        serde_json::from_slice(&fs::read(directory.join("state.json")).unwrap()).unwrap();
    assert_eq!(saved.config.max_memory_mb, 8192);
    assert_eq!(state.snapshot().unwrap().config.max_memory_mb, 8192);
    let failed: Result<(), String> = state.update(|data| {
        data.config.max_memory_mb = 512;
        Err("cancelled transaction".into())
    });
    assert!(failed.is_err());
    assert_eq!(state.snapshot().unwrap().config.max_memory_mb, 8192);
    drop(state);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
#[cfg(windows)]
fn r4_profile_uses_ordinary_paths_but_retains_its_lock() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(format!("r4-profile-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    let path = root.path().join("profile with spaces");
    fs::create_dir_all(&path).unwrap();
    let identity = path.canonicalize().unwrap();
    let state = LauncherState::load_from(identity.clone()).unwrap();
    assert!(matches!(LauncherState::load_from(path.clone()), Err(ProfileLoadError::InUse(_))));
    assert_eq!(state.data_dir, path);
    assert!(!state.data_dir.join("cache/example.jar").to_string_lossy().starts_with(r"\\?\"));
}

#[test]
fn unavailable_primary_storage_falls_back_without_panicking() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("core-tests")
        .join(format!("storage-fallback-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let primary = root.join("primary-is-a-file");
    fs::write(&primary, b"not a directory").unwrap();
    let fallback = root.join("fallback");

    let state =
        LauncherState::load_with_fallback(Ok(primary), || Ok(fallback.clone())).unwrap();
    assert_eq!(fs::canonicalize(&state.data_dir).unwrap(), fs::canonicalize(&fallback).unwrap());
    assert!(fallback.join("state.json").exists());

    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn visual_config_migration_preserves_existing_data_and_defaults() {
    let mut old = serde_json::to_value(Persisted {
        accounts: vec![Account {
            id: "account".into(),
            ..Default::default()
        }],
        instances: vec![Instance {
            id: "instance".into(),
            ..Default::default()
        }],
        ..Default::default()
    })
    .unwrap();
    old.as_object_mut()
        .unwrap()
        .insert("futureRootSetting".into(), serde_json::json!(true));
    let config = old
        .get_mut("config")
        .and_then(Value::as_object_mut)
        .unwrap();
    config.insert("accentColor".into(), Value::String("#112233".into()));
    for field in [
        "effects",
        "accentSource",
        "language",
        "soundEnabled",
        "notificationsEnabled",
        "worldScene",
        "worldMaterial",
    ] {
        config.remove(field);
    }
    config.insert("futureVisualSetting".into(), serde_json::json!("kept"));

    let migrated = migrate_state_json(old).unwrap();
    assert_eq!(migrated["config"]["worldScene"], "horizon");
    assert_eq!(migrated["config"]["worldMaterial"], "lattice");
    let decoded: Persisted = serde_json::from_value(migrated).unwrap();
    assert_eq!(decoded.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(decoded.config.effects, "full");
    assert_eq!(decoded.config.accent_source, "custom");
    assert_eq!(decoded.config.language, "system");
    assert!(!decoded.config.sound_enabled);
    assert_eq!(decoded.config.saved_config()["notificationsEnabled"], true);
    assert_eq!(decoded.accounts[0].id, "account");
    assert_eq!(decoded.instances[0].id, "instance");

    let mut branded = serde_json::to_value(Persisted::default()).unwrap();
    let branded_config = branded
        .get_mut("config")
        .and_then(Value::as_object_mut)
        .unwrap();
    // An old profile that still carries the retired brand colour and had
    // no accent source. The migration must treat it as system-following.
    branded_config.insert("accentColor".into(), Value::String("#b4f17a".into()));
    branded_config.remove("accentSource");
    let branded: Persisted =
        serde_json::from_value(migrate_state_json(branded).unwrap()).unwrap();
    assert_eq!(branded.config.accent_source, "system");
    assert_eq!(branded.config.accent_color, DEFAULT_ACCENT_COLOR);
}

#[test]
fn crystal_world_config_choices_survive_migration_and_round_trip() {
    let old = serde_json::json!({
        "config": { "worldScene": "massif", "worldMaterial": "solid" },
        "accounts": [], "instances": []
    });
    let decoded: Persisted = serde_json::from_value(migrate_state_json(old).unwrap()).unwrap();
    let saved = serde_json::to_value(decoded).unwrap();
    assert_eq!(saved["config"]["worldScene"], "massif");
    assert_eq!(saved["config"]["worldMaterial"], "solid");
}

#[test]
fn legacy_lumen_config_migrates_to_steve_without_losing_user_data() {
    let mut old = serde_json::to_value(Persisted {
        accounts: vec![Account {
            id: "account".into(),
            ..Default::default()
        }],
        instances: vec![Instance {
            id: "instance".into(),
            ..Default::default()
        }],
        ..Default::default()
    })
    .unwrap();
    old["config"]["defaultSkin"] = Value::String("lumen".into());

    let migrated = migrate_state_json(old).unwrap();
    let decoded: Persisted = serde_json::from_value(migrated).unwrap();
    assert_eq!(decoded.config.default_skin, "steve");
    assert_eq!(decoded.accounts[0].id, "account");
    assert_eq!(decoded.instances[0].id, "instance");
}

#[test]
fn existing_state_json_migrates_to_a_game_folder_list_and_managed_kinds() {
    let old = serde_json::json!({
        "schemaVersion": 1,
        "config": { "gameDirectory": "D:/Old/.minecraft", "maxMemoryMb": 3072 },
        "accounts": [{ "id": "account" }],
        "instances": [{
            "id": "managed-1", "name": "Old", "versionId": "1.21.1",
            "gameDirectory": "D:/Old/.minecraft/instances/managed-1"
        }]
    });
    let migrated = migrate_state_json(old).unwrap();
    assert_eq!(migrated["schemaVersion"], CURRENT_SCHEMA_VERSION);
    assert_eq!(migrated["config"]["gameFolders"][0]["path"], "D:/Old/.minecraft");
    assert_eq!(migrated["config"]["gameFolders"][0]["active"], true);
    assert_eq!(migrated["instances"][0]["kind"], "managed");
    let decoded: Persisted = serde_json::from_value(migrated).unwrap();
    assert_eq!(decoded.config.max_memory_mb, 3072);
    assert_eq!(decoded.config.game_folders.len(), 1);
    assert_eq!(decoded.config.game_directory, "D:/Old/.minecraft");
    assert_eq!(decoded.accounts[0].id, "account");
    assert_eq!(decoded.instances[0].kind, "managed");
    assert_eq!(
        decoded.instances[0].game_folder, "D:/Old/.minecraft",
        "a legacy managed instance belongs to the folder that held its record"
    );
}

#[test]
fn migration_uses_each_managed_record_own_game_directory_root() {
    let old = serde_json::json!({
        "schemaVersion": 1,
        "config": { "gameDirectory": "D:/Active/.minecraft" },
        "instances": [
            {
                "id": "active", "name": "Active", "versionId": "1.21.1",
                "gameDirectory": "D:/Active/.minecraft/instances/active"
            },
            {
                "id": "other", "name": "Other", "versionId": "1.20.1",
                "gameDirectory": "E:/Other/.minecraft/instances/other"
            }
        ]
    });
    let decoded: Persisted = serde_json::from_value(migrate_state_json(old).unwrap()).unwrap();
    assert_eq!(decoded.instances[0].game_folder, "D:/Active/.minecraft");
    assert_eq!(
        decoded.instances[1].game_folder, "E:/Other/.minecraft",
        "the record's own root wins over the active folder"
    );
}

#[test]
fn a_schema_two_managed_record_without_a_game_folder_is_adopted_by_the_legacy_folder() {
    let mut state = serde_json::to_value(Persisted::default()).unwrap();
    state["config"]["gameDirectory"] = Value::String("E:/Games/legacy".into());
    state["config"]["gameFolders"] = serde_json::json!([
        { "path": "E:/Games/legacy", "label": "", "active": true }
    ]);
    state["instances"] = serde_json::json!([{
        "id": "managed-2", "name": "Kept", "versionId": "1.20.1",
        "gameDirectory": "E:/Games/legacy/instances/managed-2",
        "kind": "managed"
    }]);
    let migrated = migrate_state_json(state).unwrap();
    let decoded: Persisted = serde_json::from_value(migrated).unwrap();
    assert_eq!(decoded.instances[0].game_folder, "E:/Games/legacy");
    // Version records keep their own folder even when the field is absent.
    let mut version = serde_json::to_value(decoded).unwrap();
    version["instances"][0]["kind"] = Value::String("version".into());
    version["instances"][0].as_object_mut().unwrap().remove("gameFolder");
    let decoded: Persisted =
        serde_json::from_value(migrate_state_json(version).unwrap()).unwrap();
    assert!(decoded.instances[0].game_folder.is_empty());
}

#[test]
#[cfg(windows)]
fn m2_upgraded_managed_records_stay_in_a_listed_folder_spelling() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("managed-folders-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
    // The common setup: the configured %APPDATA%\.minecraft is a junction
    // to another drive, and beta.2 stored managed directories under the
    // canonical root it resolved to.
    let real = holder.path().join("real-mc");
    fs::create_dir_all(real.join("instances/linked")).unwrap();
    let link = holder.path().join("appdata-minecraft");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", &text(&link), &text(&real)])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
    // A folder the user played in before changing the game directory.
    let old = holder.path().join("old-mc");
    fs::create_dir_all(old.join("instances/moved")).unwrap();
    let canonical = display_profile_path(&real.canonicalize().unwrap());
    let link_text = text(&link);
    let old_text = text(&old);
    let data_dir = holder.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let beta2 = serde_json::json!({
        "schemaVersion": 1,
        "config": { "gameDirectory": link_text },
        "instances": [
            { "id": "linked", "name": "Linked", "versionId": "1.21.1",
              "gameDirectory": format!("{canonical}\\instances\\linked") },
            { "id": "moved", "name": "Moved", "versionId": "1.20.1",
              "gameDirectory": format!("{old_text}\\instances\\moved") },
            { "id": "plain", "name": "Plain", "versionId": "1.20.1",
              "gameDirectory": format!("{link_text}\\instances\\plain") }
        ]
    });
    fs::write(data_dir.join(STATE_FILE), beta2.to_string()).unwrap();

    let state = LauncherState::load_from(data_dir.clone()).unwrap();
    let data = state.snapshot().unwrap();
    let folder = |id: &str| {
        data.instances
            .iter()
            .find(|instance| instance.id == id)
            .unwrap()
            .game_folder
            .clone()
    };
    assert_eq!(folder("linked"), link_text, "the canonical root takes the configured spelling");
    assert_eq!(folder("plain"), link_text);
    assert_eq!(folder("moved"), old_text);
    let roots = data.config.game_folder_roots();
    for instance in &data.instances {
        assert!(
            roots.iter().any(|root| same_game_folder_path(root, &instance.game_folder)),
            "{} lives in a listed folder: {roots:?}",
            instance.id
        );
    }
    let restored = data
        .config
        .game_folders
        .iter()
        .find(|entry| same_game_folder_path(&entry.path, &old_text))
        .unwrap();
    assert!(!restored.active, "a restored folder does not take over the active one");
    // The migration was written once: the stored state already has it.
    let stored: Value = serde_json::from_slice(&fs::read(data_dir.join(STATE_FILE)).unwrap()).unwrap();
    assert_eq!(stored["instances"][0]["gameFolder"], link_text.as_str());

    // Each record shows up in the library of its own folder.
    let visible = |state: &LauncherState| -> Vec<String> {
        crate::commands::active_folder_instances(&state.snapshot().unwrap())
            .into_iter()
            .map(|instance| instance.id)
            .collect()
    };
    crate::commands::set_active_game_folder_inner(&state, &link_text).unwrap();
    let linked = visible(&state);
    assert!(linked.contains(&"linked".to_owned()) && linked.contains(&"plain".to_owned()), "{linked:?}");
    crate::commands::set_active_game_folder_inner(&state, &old_text).unwrap();
    assert_eq!(visible(&state), ["moved"]);

    // Only records the migration itself assigned are adopted, once: a
    // folder the user removes later stays removed.
    state
        .update(|data| {
            data.config.game_directory = link_text.clone();
            data.config
                .game_folders
                .retain(|entry| !same_game_folder_path(&entry.path, &old_text));
            data.config.normalize_game_folders();
            Ok(())
        })
        .unwrap();
    drop(state);
    let reloaded = LauncherState::load_from(data_dir).unwrap();
    assert!(!reloaded
        .snapshot()
        .unwrap()
        .config
        .game_folder_roots()
        .iter()
        .any(|root| same_game_folder_path(root, &old_text)));
}

#[test]
fn an_update_that_changes_nothing_leaves_state_json_and_its_generation_alone() {
    let (root, _, _) = bom_state_fixture();
    let primary = root.path().join("primary");
    let state = LauncherState::load_from(primary.clone()).unwrap();
    let file = primary.join(STATE_FILE);
    let before = fs::read(&file).unwrap();
    state.update(|_| Ok(())).unwrap();
    assert_eq!(fs::read(&file).unwrap(), before, "an unchanged update must not write");
    state
        .update(|data| {
            data.config.theme = "dark".into();
            Ok(())
        })
        .unwrap();
    let after: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(after["config"]["theme"], "dark");
    assert!(after["writeGeneration"].as_u64().unwrap() > 0);
}

#[cfg(windows)]
#[test]
fn old_prefixed_profile_paths_load_plain() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("prefixed-paths-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let game = holder.path().join("game");
    fs::create_dir_all(&game).unwrap();
    let java = holder.path().join("java").join("bin").join("javaw.exe");
    let background = holder.path().join("wall.png");
    let icon = holder.path().join("icon.png");
    let plain = |path: &Path| path.to_string_lossy().replace('/', "\\");
    let verbatim = |path: &Path| format!(r"\\?\{}", plain(path));
    let mut persisted = Persisted::default();
    persisted.config.game_directory = plain(&game);
    persisted.config.game_folders = vec![GameFolder {
        path: plain(&game),
        label: String::new(),
        active: true,
        ..Default::default()
    }];
    persisted.config.java_path = plain(&java);
    persisted.config.custom_background = Some(plain(&background));
    persisted.instances.push(Instance {
        id: "old".into(),
        name: "Old".into(),
        version_id: "1.21.1".into(),
        game_directory: plain(&game.join("instances/old")),
        game_folder: plain(&game),
        kind: "version".into(),
        java_path: Some(plain(&java)),
        icon_path: Some(plain(&icon)),
        ..Default::default()
    });
    let mut raw = serde_json::to_value(&persisted).unwrap();
    raw["config"]["gameDirectory"] = serde_json::json!(verbatim(&game));
    raw["config"]["javaPath"] = serde_json::json!(verbatim(&java));
    raw["config"]["customBackground"] = serde_json::json!(verbatim(&background));
    raw["config"]["gameFolders"][0]["path"] = serde_json::json!(verbatim(&game));
    raw["instances"][0]["javaPath"] = serde_json::json!(verbatim(&java));
    raw["instances"][0]["iconPath"] = serde_json::json!(verbatim(&icon));
    raw["instances"][0]["gameDirectory"] = serde_json::json!(verbatim(&game.join("instances/old")));
    raw["instances"][0]["gameFolder"] = serde_json::json!(verbatim(&game));
    let data_dir = holder.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    fs::write(data_dir.join(STATE_FILE), serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

    let state = LauncherState::load_from(data_dir.clone()).unwrap();
    let loaded = state.snapshot().unwrap();
    assert_eq!(loaded.config.game_directory, plain(&game));
    assert_eq!(loaded.config.game_folders[0].path, plain(&game));
    assert_eq!(loaded.config.java_path, plain(&java));
    assert_eq!(loaded.config.custom_background.as_deref(), Some(plain(&background).as_str()));
    assert_eq!(loaded.instances[0].game_directory, plain(&game.join("instances/old")));
    assert_eq!(loaded.instances[0].game_folder, plain(&game));
    assert_eq!(loaded.instances[0].java_path.as_deref(), Some(plain(&java).as_str()));
    assert_eq!(loaded.instances[0].icon_path.as_deref(), Some(plain(&icon).as_str()));
    drop(state);
    let stored: Value =
        serde_json::from_slice(&fs::read(data_dir.join(STATE_FILE)).unwrap()).unwrap();
    assert_eq!(stored["config"]["javaPath"], plain(&java));
    assert_eq!(stored["config"]["customBackground"], plain(&background));
    assert_eq!(stored["instances"][0]["javaPath"], plain(&java));
}

#[cfg(windows)]
#[test]
fn migration_cleans_only_paths_safe_to_show_plain() {
    let kept = r"\\?\C:\Games\versions\Pack.";
    let long = format!(r"\\?\C:\{}", "a".repeat(300));
    let unc = r"\\?\UNC\server\share\wall.png";
    let raw = serde_json::json!({
        "config": {
            "javaPath": kept,
            "customBackground": unc,
            "gameDirectory": long,
        },
        "instances": [{
            "id": "kept",
            "javaPath": kept,
            "iconPath": r"\\?\C:\Games\versions\Pack \icon.png",
        }]
    });
    let migrated = migrate_state_json(raw).unwrap();
    assert_eq!(migrated["config"]["javaPath"], kept);
    assert_eq!(
        migrated["config"]["customBackground"],
        display_profile_path(Path::new(unc))
    );
    assert_eq!(migrated["config"]["customBackground"], r"\\server\share\wall.png");
    assert_eq!(
        migrated["config"]["gameDirectory"],
        display_profile_path(Path::new(&long))
    );
    assert_eq!(migrated["instances"][0]["javaPath"], kept);
    assert_eq!(
        migrated["instances"][0]["iconPath"],
        r"\\?\C:\Games\versions\Pack \icon.png"
    );
}

#[cfg(windows)]
#[test]
fn long_plain_process_paths_stay_usable() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("long-process-path-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let mut folder = holder.path().join("game");
    while folder.to_string_lossy().len() < 300 {
        folder = folder.join("abcdefghijklmnopqrstuvwxyz012345");
    }
    fs::create_dir_all(&folder).unwrap();
    let java = folder.join("javaw.exe");
    fs::write(&java, b"fixture").unwrap();
    let verbatim = java.canonicalize().unwrap();
    assert!(verbatim.to_string_lossy().starts_with(r"\\?\"), "{}", verbatim.display());
    let process = to_process_path(&verbatim).unwrap();
    assert!(!process.to_string_lossy().starts_with(r"\\?\"));
    assert!(process.to_string_lossy().len() > 260, "{}", process.display());
    assert!(fs::metadata(&process).is_ok_and(|metadata| metadata.is_file()));
    let stored = display_profile_path(&verbatim);
    assert_eq!(to_process_path(Path::new(&stored)).unwrap(), process);
    assert_eq!(process_path_text(Path::new(&stored)).unwrap(), process.to_string_lossy());
}
