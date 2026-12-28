use super::*;
use crate::resource_updates::update_resources_for_state;

// Stop the third transfer after two successful replacements. All three
// selections must see the same working folder, separate from the live game.
fn observe_private_update() -> (u64, bool) {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    let other = resource_directory(&state.snapshot().unwrap(), "1.21.1", None, ResourceKind::Mod).unwrap();
    assert_ne!(directory, other);
    for folder in [&directory, &other] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("keep.jar"), vec![9; 256 * 1024]).unwrap();
    }
    let cdn = RangeServer::new(vec![
        Scripted::ok(b"a2", "\"a\""), Scripted::ok(b"b2", "\"b\""), Scripted::silent(),
    ]);
    let mut installed = serde_json::json!({});
    let mut answers = Vec::new();
    let mut requests = Vec::new();
    for project in ["a", "b", "c"] {
        let old = format!("{project}1");
        let new = format!("{project}2");
        fs::write(directory.join(format!("{old}.jar")), &old).unwrap();
        for (id, day) in [(&old, 1), (&new, 2)] {
            installed[format!("{:x}", Sha512::digest(id))] = aurora_version(id, project, day, &cdn);
        }
        requests.push(aurora_request(&format!("{old}.jar"), &new));
    }
    for project in ["a", "b", "c"] {
        answers.push(json(installed.clone()));
        answers.push(json(aurora_version(&format!("{project}2"), project, 2, &cdn)));
    }
    let api = RangeServer::new(answers);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let before = c8_snapshot(&directory);
    let (update, observation) = c8_runtime().block_on(async {
        let update = update_resources_for_state(&state, "fabric-test".into(), None, requests);
        let observer = async {
            tokio::time::timeout(Duration::from_secs(30), async {
                while cdn.count() < 3 { tokio::time::sleep(Duration::from_millis(10)).await; }
            }).await.unwrap();
            let batches = crate::resource_history::batch::batch_root(directory.parent().unwrap()).unwrap();
            let work = fs::read_dir(batches).unwrap().flatten().map(|entry| entry.path().join("work"))
                .find(|path| path.is_dir()).unwrap();
            assert!(work.join("mods/a2.jar").is_file() && work.join("mods/b2.jar").is_file());
            let files = crate::file_inventory::collect_files(&work).unwrap();
            let bytes = files.iter().filter(|file| file.relative.ends_with("/keep.jar")).map(|file| file.size).sum();
            let mut same = std::pin::pin!(toggle_resource_for_state(
                &state, "fabric-test".into(), None, "mod".into(), "keep.jar".into(),
            ));
            assert!(futures_util::poll!(&mut same).is_pending(), "the active game must remain reserved");
            let switched = tokio::time::timeout(Duration::from_secs(2), toggle_resource_for_state(
                &state, "1.21.1".into(), None, "mod".into(), "keep.jar".into(),
            )).await.is_ok_and(|result| result.is_ok_and(|resource| !resource.enabled));
            let history = tokio::time::timeout(Duration::from_secs(2), crate::resource_updates::history_for_state(
                &state, "1.21.1".into(), None, ResourceKind::Mod,
            )).await.expect("another game's history must be available").unwrap();
            assert!(history.is_empty());
            let job = state.control.list().into_iter().find(|job| job.kind == "resource-update").unwrap();
            assert_eq!(job.status, "running");
            state.control.cancel(&job.id);
            (bytes, switched)
        };
        futures_util::future::join(update, observer).await
    });
    assert_eq!(update.err().unwrap().code, "download.cancelled");
    assert_eq!(c8_snapshot(&directory), before);
    assert!(resource_transactions::history(&directory).unwrap().is_empty());
    assert!(state.operation.try_lock().is_ok());
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    observation
}

#[test]
fn aurora_batch_staging_keeps_one_private_copy_of_unchanged_files() {
    assert_eq!(observe_private_update().0, 256 * 1024);
}

#[test]
fn aurora_batch_staging_does_not_block_another_game_toggle() {
    assert!(observe_private_update().1);
}

#[test]
fn aurora_batch_staging_cancel_stops_the_final_inventory_between_chunks() {
    use crate::test_points::{hook, HOOKS};
    use std::sync::atomic::{AtomicBool, Ordering};

    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a1.jar"), b"a1").unwrap();
    let unchanged = directory.join("keep.bin");
    fs::write(&unchanged, vec![7; 256 * 1024]).unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"a2", "\"a\"")]);
    let api = RangeServer::new(vec![
        json(serde_json::json!({
            format!("{:x}", Sha512::digest(b"a1")): aurora_version("a1", "Aurora", 1, &cdn),
        })),
        json(aurora_version("a2", "Aurora", 2, &cdn)),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    // Two chunks on each of the initial source scan and copy's drift check.
    for _ in 0..4 { hook(&unchanged, "sha256-chunk", || {}); }
    let active = state.clone();
    hook(&unchanged, "sha256-chunk", move || {
        let job = active.control.list().into_iter().find(|job| job.kind == "resource-update").unwrap();
        active.control.cancel(&job.id);
    });
    let read_more = Arc::new(AtomicBool::new(false));
    let observed = read_more.clone();
    hook(&unchanged, "sha256-chunk", move || { observed.store(true, Ordering::SeqCst); });
    let result = c8_runtime().block_on(update_resources_for_state(
        &state, "fabric-test".into(), None, vec![aurora_request("a1.jar", "a2")],
    ));
    HOOKS.lock().unwrap().retain(|(path, _, _)| path != &unchanged);
    assert_eq!(result.err().unwrap().code, "download.cancelled");
    assert!(directory.join("a1.jar").exists() && !directory.join("a2.jar").exists());
    assert!(resource_transactions::history(&directory).unwrap().is_empty());
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    assert!(!read_more.load(Ordering::SeqCst), "publication re-read a chunk after cancellation");
}

#[test]
fn aurora_batch_staging_restores_a_failed_same_name_replacement_before_continuing() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let cdn = RangeServer::new(vec![
        Scripted::ok(b"a2", "\"a\""), Scripted::status(404), Scripted::ok(b"c2", "\"c\""),
    ]);
    let mut local = serde_json::json!({});
    for project in ["a", "b", "c"] {
        for day in [1, 2] {
            let id = format!("{project}{day}");
            let mut version = aurora_version(&id, project, day, &cdn);
            version["files"][0]["filename"] = format!("{project}.jar").into();
            local[format!("{:x}", Sha512::digest(&id))] = version;
        }
        fs::write(directory.join(format!("{project}.jar")), format!("{project}1")).unwrap();
    }
    let before = c8_snapshot(&directory);
    let mut replies = Vec::new();
    let mut requests = Vec::new();
    for project in ["a", "b", "c"] {
        let id = format!("{project}2");
        replies.push(json(local.clone()));
        replies.push(json(local[format!("{:x}", Sha512::digest(&id))].clone()));
        requests.push(aurora_request(&format!("{project}.jar"), &id));
    }
    let api = RangeServer::new(replies);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(update_resources_for_state(
        &state, "fabric-test".into(), None, requests,
    )).unwrap();
    assert_eq!(result.failed, [1]);
    assert_eq!(fs::read(directory.join("a.jar")).unwrap(), b"a2");
    assert_eq!(fs::read(directory.join("b.jar")).unwrap(), b"b1");
    assert_eq!(fs::read(directory.join("c.jar")).unwrap(), b"c2");
    let history = resource_transactions::history(&directory).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].items.len(), 2);
    crate::resource_history::batch::rollback(
        directory.parent().unwrap(), history[0].update_id.strip_prefix("batch/").unwrap(), None,
    ).unwrap();
    assert_eq!(c8_snapshot(&directory), before);
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn aurora_batch_staging_ends_admission_without_unlocking_under_an_active_writer() {
    let (root, state) = resource_fixture();
    let active = mods(&state).parent().unwrap().to_owned();
    let other = root.join("versions/1.21.1");
    c8_runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let lock = state.operation.clone().lock_owned().await;
            let owner = state.private_game_work(lock, &active);
            let mut same = std::pin::pin!(state.local_game_operation(|| Ok(active.clone())));
            assert!(futures_util::poll!(&mut same).is_pending());
            let admitted = state.local_game_operation(|| Ok(other.clone())).await;
            let mut waiting = std::pin::pin!(state.local_game_operation(|| Ok(other.clone())));
            assert!(futures_util::poll!(&mut waiting).is_pending());
            drop(owner);
            assert!(state.operation.try_lock().is_err());
            let mut late = std::pin::pin!(state.local_game_operation(|| Ok(other.clone())));
            assert!(futures_util::poll!(&mut late).is_pending());
            drop(admitted);
            let held = same.await;
            assert!(futures_util::poll!(&mut waiting).is_pending());
            drop(held);
            drop(late.await);
            drop(waiting.await);
            assert!(state.operation.try_lock().is_ok());
        }).await.expect("local operations must release both locks");
    });
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn aurora_batch_staging_checks_the_unchanged_private_file_once_at_publication() {
    use crate::test_points::{hook, HOOKS};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let keep = directory.join("keep.jar");
    fs::write(&keep, vec![3; 64 * 1024]).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let identity_reads = Arc::new(AtomicUsize::new(0));
    let ids = identity_reads.clone();
    let observed = count.clone();
    let batches = crate::resource_history::batch::batch_root(directory.parent().unwrap()).unwrap();
    let stage = batches.clone();
    // The second live scan verifies the initial copy. Count subsequent
    // SHA-256 reads at the stable private path, including publication.
    hook(&keep, "sha256-chunk", || {});
    hook(&keep, "sha256-chunk", move || {
        let work = fs::read_dir(&stage).unwrap().flatten().map(|entry| entry.path().join("work"))
            .find(|path| path.is_dir()).unwrap();
        for _ in 0..100 {
            let counter = observed.clone();
            hook(&work.join("mods/keep.jar"), "sha256-chunk", move || {
                counter.fetch_add(1, Ordering::SeqCst);
            });
            let identity = ids.clone();
            hook(&work.join("mods/keep.jar"), "resource-identity", move || {
                identity.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    let projects: Vec<_> = (0..20).map(|index| format!("mod{index}")).collect();
    let cdn = RangeServer::new(projects.iter().map(|name| {
        Scripted::ok(format!("{name}-new").as_bytes(), "\"v2\"")
    }).collect());
    let mut installed = serde_json::json!({});
    let mut requests = Vec::new();
    let mut answers = Vec::new();
    for name in &projects {
        fs::write(directory.join(format!("{name}.jar")), name).unwrap();
        installed[format!("{:x}", Sha512::digest(name))] = aurora_version(name, name, 1, &cdn);
    }
    for name in &projects {
        let id = format!("{name}-new");
        let new = aurora_version(&id, name, 2, &cdn);
        requests.push(aurora_request(&format!("{name}.jar"), &id));
        answers.push(json(installed.clone()));
        answers.push(json(new.clone()));
        installed[format!("{:x}", Sha512::digest(&id))] = new;
    }
    let api = RangeServer::new(answers);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(update_resources_for_state(
        &state, "fabric-test".into(), None, requests,
    )).unwrap();
    HOOKS.lock().unwrap().retain(|(path, _, _)| !path.starts_with(&batches));
    assert!(result.failed.is_empty(), "{:?}", result.failure);
    assert_eq!(cdn.count(), 20);
    assert_eq!(resource_transactions::history(&directory).unwrap()[0].items.len(), 20);
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(identity_reads.load(Ordering::SeqCst), 1);
}

#[test]
fn aurora_batch_staging_refuses_drift_in_the_live_or_private_folder() {
    for private in [false, true] {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a1.jar"), b"a1").unwrap();
        let keep = directory.join("keep.bin");
        fs::write(&keep, b"original").unwrap();
        let batches = crate::resource_history::batch::batch_root(directory.parent().unwrap()).unwrap();
        let edited = keep.clone();
        // A same-size edit after this file's last initial hash is invisible
        // to the copy's source check, but must block publication.
        crate::test_points::hook(&keep, "sha256-chunk", || {});
        crate::test_points::hook(&keep, "sha256-chunk", move || {
            let path = if private {
                fs::read_dir(&batches).unwrap().flatten()
                    .map(|entry| entry.path().join("work/copy-mods/keep.bin"))
                    .find(|path| path.is_file()).unwrap()
            } else {
                edited
            };
            fs::write(path, b"modified").unwrap();
        });
        let cdn = RangeServer::new(vec![Scripted::ok(b"a2", "\"a\"")]);
        let api = RangeServer::new(vec![
            json(serde_json::json!({
                format!("{:x}", Sha512::digest(b"a1")): aurora_version("a1", "Aurora", 1, &cdn),
            })),
            json(aurora_version("a2", "Aurora", 2, &cdn)),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime().block_on(update_resources_for_state(
            &state, "fabric-test".into(), None, vec![aurora_request("a1.jar", "a2")],
        ));
        assert_eq!(cdn.count(), 1);
        let error = result.err().unwrap();
        assert_eq!(error.code, if private { "resource.planChanged" } else { "resource.batchConflict" });
        assert_eq!(fs::read(&keep).unwrap(), if private { b"original" } else { b"modified" });
        assert_eq!(fs::read(directory.join("a1.jar")).unwrap(), b"a1");
        assert!(!directory.join("a2.jar").exists());
        assert!(resource_transactions::history(&directory).unwrap().is_empty());
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }
}

#[test]
fn aurora_batch_staging_rechecks_the_selected_game_before_claiming_publication() {
    use crate::test_points::hook;
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let first = directory.join("a1.jar");
    fs::write(&first, b"a1").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"a2", "\"a\"")]);
    let api = RangeServer::new(vec![
        json(serde_json::json!({
            format!("{:x}", Sha512::digest(b"a1")): aurora_version("a1", "Aurora", 1, &cdn),
        })),
        json(aurora_version("a2", "Aurora", 2, &cdn)),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let changed = state.clone();
    for _ in 0..2 { hook(&first, "sha256-chunk", || {}); }
    hook(&first, "sha256-chunk", move || {
        changed.update(|data| { data.config.version_isolation = false; Ok(()) }).unwrap();
    });
    let result = c8_runtime().block_on(update_resources_for_state(
        &state, "fabric-test".into(), None, vec![aurora_request("a1.jar", "a2")],
    ));
    assert_eq!(cdn.count(), 1);
    assert_eq!(result.err().unwrap().code, "resource.planChanged");
    assert_eq!(fs::read(&first).unwrap(), b"a1");
    assert!(!directory.join("a2.jar").exists() && !root.join("mods/a2.jar").exists());
    assert!(resource_transactions::history(&directory).unwrap().is_empty());
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}
