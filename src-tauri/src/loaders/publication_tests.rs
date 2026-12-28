use super::*;

const SHARED: &str = "org/example/shared/1/shared-1.jar";

fn publication_state(root: &Path) -> LauncherState {
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = root.join("game").to_string_lossy().into_owned();
    data.config.game_folders.clear();
    data.config.download_source = "official".into();
    LauncherState::test_fixture(root.join("data"), data, crate::storage::test_client())
}

fn stage_library(root: &Path, bytes: &[u8]) -> PathBuf {
    let path = root.join("libraries").join(SHARED);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

fn loader_profile() -> Value {
    json!({
        "id":"loader","inheritsFrom":"vanilla","mainClass":"example.Main",
        "libraries":[local_library("org.example:shared:1", SHARED, b"replacement")]
    })
}

/// Leave the real publication future suspended immediately after a rename.
/// Forgetting it simulates process termination without invoking Rust cleanup.
async fn interrupted(root: &Path) -> PathBuf {
    interrupted_install(root, false).await
}

async fn interrupted_install(root: &Path, mixed: bool) -> PathBuf {
    let (game, stage) = (root.join("game"), root.join("stage"));
    let live = stage_library(&game, b"original");
    stage_library(&stage, b"replacement");
    if mixed {
        fs::write(stage.join("libraries/processor.jar"), b"generated").unwrap();
        let old = game.join("versions/loader/loader.json");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(old, br#"{"id":"loader","inheritsFrom":"vanilla","note":"old"}"#).unwrap();
        // Pause after both copies have moved.
        crate::test_points::hook(&game, "library", || {});
    }
    let state = Arc::new(publication_state(root));
    let task = state.control.begin("loader", "fixture", "Fixture").unwrap();
    let (sent, reached) = tokio::sync::oneshot::channel();
    let paused = state.clone();
    crate::test_points::hook(&game, "library", move || {
        paused.control.set_paused(&task, true);
        sent.send(()).unwrap();
    });
    let profile = loader_profile();
    let install = Box::pin(commit_staged_libraries(&state, &stage, &game, &profile, vec![], &[]));
    match futures_util::future::select(reached, install).await {
        futures_util::future::Either::Left((Ok(()), install)) => std::mem::forget(install),
        _ => panic!("publication did not pause after the library rename"),
    }
    assert_eq!(fs::read(&live).unwrap(), b"replacement");
    assert_eq!(game.join("versions/loader/loader.json").exists(), mixed);
    live
}

#[test]
fn offline_vanilla_launch_recovers_an_interrupted_shared_library() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-restart");
        let live = interrupted(&root).await;
        let mut state = publication_state(&root);
        state.fail_client("offline");
        let config = state.snapshot().unwrap().config;
        let vanilla = root.join("game/versions/vanilla");
        fs::create_dir_all(&vanilla).unwrap();
        let sha1 = |bytes: &[u8]| format!("{:x}", Sha1::digest(bytes));
        let profile = serde_json::to_vec(&json!({
            "id":"vanilla","mainClass":"net.minecraft.client.main.Main",
            "libraries":[{"name":"org.example:shared:1","downloads":{"artifact":{
                "path":SHARED,"sha1":sha1(b"original"),"size":8,
                "url":format!("https://libraries.minecraft.net/{SHARED}")
            }}}],
            "downloads":{"client":{"sha1":sha1(b"client"),"size":6,
                "url":"https://piston-data.mojang.com/v1/objects/fixture/client.jar"}}
        })).unwrap();
        fs::write(vanilla.join("vanilla.json"), &profile).unwrap();
        fs::write(vanilla.join("vanilla.jar"), b"client").unwrap();
        let manifest = json!({
            "latest":{"release":"vanilla","snapshot":"vanilla"},
            "versions":[{"id":"vanilla","type":"release","sha1":sha1(&profile),
                "url":"https://piston-meta.mojang.com/v1/packages/vanilla.json"}]
        });
        crate::manifests::cache_manifest(&state, &serde_json::to_vec(&manifest).unwrap(), false).await;
        let launch = crate::minecraft::install_with_config(
            &state, None, "vanilla", &config, false, &|_| panic!("must remain offline"),
        ).await;
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert_eq!(launch.unwrap().0.downloaded, 0);
        assert_eq!(fs::read_dir(live.parent().unwrap()).unwrap().count(), 1);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn cancellation_keeps_a_later_edit_and_the_original_backup() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-edited");
        let (game, stage) = (root.join("game"), root.join("stage"));
        let live = stage_library(&game, b"original");
        stage_library(&stage, b"replacement");
        let state = Arc::new(publication_state(&root));
        let task = state.control.begin("loader", "fixture", "Fixture").unwrap();
        let (cancel, edited) = (state.clone(), live.clone());
        crate::test_points::hook(&game, "library", move || {
            fs::write(edited, b"external").unwrap();
            cancel.control.cancel(&task);
        });
        let result = commit_staged_libraries(&state, &stage, &game, &loader_profile(), vec![], &[]).await;
        assert!(result.is_err());
        assert_eq!(fs::read(&live).unwrap(), b"external");
        assert!(fs::read_dir(live.parent().unwrap()).unwrap().flatten()
            .any(|entry| fs::read(entry.path()).unwrap() == b"original"));
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

fn sibling(live: &Path, extension: &str) -> PathBuf {
    fs::read_dir(live.parent().unwrap()).unwrap().flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|name| name == extension)).unwrap()
}

#[test]
fn repeated_recovery_finishes_a_mixed_reinstall_without_touching_the_old_profile() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-mixed");
        let game = root.join("game");
        let live = interrupted_install(&root, true).await;
        let generated = game.join("libraries/processor.jar");
        assert_eq!(fs::read(&generated).unwrap(), b"generated");
        let state = publication_state(&root);
        let recover = || crate::loader_publication::recover(&state, &game);
        // A conflict in one entry cannot strand the rest. A later retry must
        // not remove a same-hash file that appeared after the first rollback.
        fs::write(&live, b"other").unwrap();
        assert!(recover().is_err());
        assert!(!generated.exists());
        fs::write(&generated, b"generated").unwrap();
        fs::remove_file(&live).unwrap();
        recover().unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert_eq!(fs::read(&generated).unwrap(), b"generated");
        assert_eq!(fs::read(game.join("versions/loader/loader.json")).unwrap(),
            br#"{"id":"loader","inheritsFrom":"vanilla","note":"old"}"#);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn scan_restores_a_parked_library_only_after_its_drive_and_games_are_ready() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-parked");
        let game = root.join("game");
        let live = interrupted(&root).await;
        // Recreate the other interruption point, between the two renames.
        let backup = sibling(&live, "bak");
        let pending = backup.with_extension("tmp");
        fs::rename(&live, &pending).unwrap();
        let unrelated = live.with_extension("launcher-other.bak");
        fs::write(&unrelated, b"unrelated").unwrap();
        let state = publication_state(&root);
        let scan = || crate::instance_scan::sync_version_instances(&state).unwrap();
        fs::rename(&game, root.join("away")).unwrap();
        scan();
        fs::rename(root.join("away"), &game).unwrap();
        let installing = state.operation.try_lock().unwrap();
        scan();
        assert!(!live.exists());
        drop(installing);
        state.games.unsettled.store(true, std::sync::atomic::Ordering::Release);
        scan();
        assert!(!live.exists());
        state.games.unsettled.store(false, std::sync::atomic::Ordering::Release);
        state.games.fixture_running_root(&game);
        scan();
        assert!(!live.exists());
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        drop(state);
        let state = publication_state(&root);
        crate::instance_scan::sync_version_instances(&state).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert!(!backup.exists() && !pending.exists());
        fs::write(&live, b"later").unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"later");
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn a_committed_profile_keeps_new_bytes_but_an_unrelated_profile_defers_recovery() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-committed");
        let live = interrupted(&root).await;
        let backup = sibling(&live, "bak");
        let path = root.join("game/versions/loader/loader.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let state = publication_state(&root);
        let scan = || crate::instance_scan::sync_version_instances(&state).unwrap();
        fs::write(&path, br#"{"id":"loader","note":"later edit"}"#).unwrap();
        scan();
        assert_eq!(fs::read(&live).unwrap(), b"replacement");
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        // A crash after the atomic profile write but before backup cleanup.
        let committed = serde_json::to_vec_pretty(&loader_profile()).unwrap();
        fs::write(&path, &committed).unwrap();
        scan();
        assert_eq!(fs::read(&live).unwrap(), b"replacement");
        assert_eq!(fs::read(&path).unwrap(), committed);
        assert!(!backup.exists());
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn a_changed_backup_is_never_restored_or_deleted_and_recovery_can_retry() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-foreign");
        let live = interrupted(&root).await;
        let backup = sibling(&live, "bak");
        fs::write(&backup, b"foreign").unwrap();
        let state = publication_state(&root);
        let recover = || crate::loader_publication::recover(&state, &root.join("game"));
        assert!(recover().is_err());
        assert_eq!(fs::read(&live).unwrap(), b"replacement");
        assert_eq!(fs::read(&backup).unwrap(), b"foreign");
        fs::write(&backup, b"original").unwrap();
        recover().unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert!(!backup.exists());
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn partial_publication_preserves_an_unreached_same_hash_file() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-partial");
        let (game, stage) = (root.join("game"), root.join("stage"));
        let live = game.join("libraries").join(SHARED);
        let other = game.join("libraries/other.jar");
        stage_library(&stage, b"replacement");
        fs::write(stage.join("libraries/other.jar"), b"second").unwrap();
        let mut profile = loader_profile();
        profile["libraries"].as_array_mut().unwrap().push(local_library("test:other:1", "other.jar", b"second"));
        let state = Arc::new(publication_state(&root));
        let files = prepare_loader_profiles(&state, &game, Some(&stage), &mut profile, &|_, _, _| {}).await.unwrap();
        let task = state.control.begin("loader", "fixture", "Fixture").unwrap();
        let (cancel, created) = (state.clone(), other.clone());
        crate::test_points::hook(&game, "library", move || {
            // Another writer wins a later, initially vacant path.
            fs::write(created, b"second").unwrap();
            cancel.control.cancel(&task);
        });
        let result = commit_staged_libraries(&state, &stage, &game, &profile, files, &[]).await;
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
        assert!(!live.exists());
        assert_eq!(fs::read(&other).unwrap(), b"second");
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn retaining_a_compatible_profile_still_commits_its_library_repair() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-retained");
        let (game, stage) = (root.join("game"), root.join("stage"));
        let live = stage_library(&game, b"damaged");
        stage_library(&stage, b"replacement");
        let mut profile = loader_profile();
        profile["libraries"][0]["name"] = json!("net.minecraftforge:forge:vanilla-47:client");
        profile["launcherMetadata"] = json!({"loader":"forge","loaderVersion":"47"});
        let path = game.join("versions/loader/loader.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut retained = profile.clone();
        retained["arguments"] = json!({"jvm":["-Dcustom=true"]});
        let bytes = serde_json::to_vec(&retained).unwrap();
        fs::write(&path, &bytes).unwrap();
        let state = publication_state(&root);
        commit_staged_libraries(&state, &stage, &game, &profile, vec![], &[]).await.unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&live).unwrap(), b"replacement");
        assert_eq!(fs::read_dir(live.parent().unwrap()).unwrap().count(), 1);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

fn pending_record(state: &LauncherState) -> PathBuf {
    fs::read_dir(state.data_dir.join("installers")).unwrap().flatten()
        .map(|entry| entry.path()).find(|path| path.extension().is_some_and(|ext| ext == "json")).unwrap()
}

#[test]
fn interrupted_cleanup_never_replays_a_finished_publication() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-cleanup");
        let game = root.join("game");
        let live = interrupted(&root).await;
        let backup = sibling(&live, "bak");
        let state = publication_state(&root);
        let path = game.join("versions/loader/loader.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, serde_json::to_vec_pretty(&loader_profile()).unwrap()).unwrap();
        let record = pending_record(&state);
        let done = record.with_extension("done");
        fs::rename(&record, &done).unwrap();
        fs::write(&live, b"later edit").unwrap();
        fs::write(&backup, b"unrelated").unwrap();
        crate::loader_publication::recover(&state, &game).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"later edit");
        assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
        assert!(!done.exists());
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn damaged_records_and_unrelated_siblings_are_left_for_retry() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = test_root("library-record");
        let game = root.join("game");
        let live = interrupted(&root).await;
        let backup = sibling(&live, "bak");
        let state = publication_state(&root);
        let record = pending_record(&state);
        let bytes = fs::read(&record).unwrap();
        let other = root.join("other");
        let other_live = stage_library(&other, b"replacement");
        let other_backup = other_live.with_file_name(backup.file_name().unwrap());
        fs::write(&other_backup, b"original").unwrap();
        crate::loader_publication::recover(&state, &other).unwrap();
        for broken in [b"{".as_slice(), b"{}"] {
            fs::write(&record, broken).unwrap();
            assert!(crate::loader_publication::recover(&state, &game).is_err());
            assert_eq!(fs::read(&backup).unwrap(), b"original");
            assert_eq!(fs::read(&live).unwrap(), b"replacement");
            assert_eq!(fs::read(&record).unwrap(), broken);
        }
        fs::write(&record, &bytes).unwrap();
        crate::loader_publication::recover(&state, &game).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"original");
        assert_eq!(fs::read(&other_live).unwrap(), b"replacement");
        assert_eq!(fs::read(&other_backup).unwrap(), b"original");
        assert!(!record.exists());
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}
