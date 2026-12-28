use crate::{errors::expected, models::Persisted, resource_downloads::file_sha512, resource_transactions::*};
use sha2::Digest;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/resource-transaction-tests")
        .join(uuid::Uuid::new_v4().to_string())
}
fn cleanup(path: &Path) {
    let parent =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-transaction-tests");
    assert!(
        path.is_absolute()
            && path.starts_with(parent)
            && path.file_name().unwrap().to_string_lossy().len() == 36
    );
    fs::remove_dir_all(path).unwrap();
}
fn setup() -> (PathBuf, PathBuf, PathBuf, PathBuf, Journal) {
    let root = root();
    let directory = root.join("mods");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("unknown-user.jar"), b"private user jar").unwrap();
    fs::write(directory.join("old.jar"), b"old").unwrap();
    let history = history_root(&directory).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = history.join(&id);
    let next = transaction.join("next");
    fs::create_dir_all(&next).unwrap();
    fs::write(next.join("unknown-user.jar"), b"private user jar").unwrap();
    fs::write(next.join("new.jar"), b"new").unwrap();
    let journal = Journal {
        id: id.clone(),
        name: "Update".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        status: "staged".into(),
        directory: directory.to_string_lossy().into_owned(),
        projects: vec!["project".into()],
        before_exists: true, returning_inventory: None,
        before: inventory(&directory).unwrap(),
        after: inventory(&next).unwrap(),
    };
    let path = journal_path(&history, &id).unwrap();
    (root, directory, transaction, path, journal)
}

#[test]
fn damaged_history_keeps_recovery_visible_and_writes_guarded() {
    let (root, directory, _, path, journal) = setup();
    save_journal(&path, &journal).unwrap();
    let mut bad = journal.clone();
    bad.id = uuid::Uuid::new_v4().to_string();
    bad.status = "unknown".into();
    let damaged = journal_path(&history_root(&directory).unwrap(), &bad.id).unwrap();
    fs::create_dir_all(damaged.parent().unwrap()).unwrap();
    for bytes in [b"{".to_vec(), serde_json::to_vec(&bad).unwrap()] {
        fs::write(&damaged, bytes).unwrap();
        let rows = history(&directory).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].update_id, journal.id);
        assert!(rows[0].can_recover);
    }
    recover_one(&directory, &journal.id).unwrap();
    let error = expected(require_no_pending(&directory).unwrap_err());
    assert_eq!(error.code, "resource.historyUnreadable");
    assert_eq!(error.params["path"], damaged.parent().unwrap().to_string_lossy().as_ref());
    fs::remove_file(&damaged).unwrap();
    require_no_pending(&directory).unwrap();
    cleanup(&root);
}

#[test]
fn scan_skips_a_file_removed_after_enumeration() {
    let root = root();
    let directory = root.join("mods");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("vanished.jar");
    fs::write(&path, b"temporary").unwrap();
    let api = crate::storage::test_client();
    let state = LauncherState::test_fixture(root.join("data"), Persisted::default(), api.clone());
    tauri::async_runtime::block_on(async {
        let task = state.control.begin("resource-check", "test", "test").unwrap();
        state.control.set_paused(&task, true);
        let mut pending = std::pin::pin!(scan(&state, &api, &directory, ResourceKind::Mod, None));
        assert!(futures_util::poll!(&mut pending).is_pending());
        fs::remove_file(&path).unwrap();
        state.control.set_paused(&task, false);
        let entries = pending.await;
        state.control.finish(&task, None);
        assert!(entries.unwrap().is_empty());
    });
    drop(state);
    cleanup(&root);
}

#[test]
fn changed_removal_aborts_before_installing_the_replacement() {
    let root = root();
    let directory = root.join("mods");
    fs::create_dir_all(&directory).unwrap();
    let old = directory.join("old.jar");
    fs::write(&old, b"old").unwrap();
    let local = LocalEntry {
        file_name: "old.jar".into(), enabled: true, hash: file_sha512(&old).unwrap(),
        version: Some(chain_version("project", None)),
    };
    let node = Node { version: chain_version("project", None), enabled: true };
    let action = actions(vec![node], &[local]).unwrap().pop().unwrap();
    fs::write(&old, b"new").unwrap();
    let state = Arc::new(LauncherState::test_fixture(
        root.join("data"), Persisted::default(), crate::storage::test_client(),
    ));
    let entry = InstallEntry {
        source: (), verify: |_, path| Ok(path.is_file()), destination: action.destination.clone(),
        keep: action.keep, remove: action.remove,
    };
    let result = tauri::async_runtime::block_on(install_entries(
        &state, &directory, "Fixture", InstallSource::Modrinth, action.destination,
        vec![], vec![entry], ResourceKind::Mod, None, None,
        |_, next, _| async move {
            let path = next.join("project.jar");
            fs::write(&path, b"replacement").unwrap();
            Ok(StagedFile { path, written: true })
        },
    ));
    let retained = fs::read(&old);
    let history = history(&directory).unwrap();
    drop(state);
    cleanup(&root);
    let error = result.err().expect("a different file was displaced");
    assert_eq!(expected(error).code, "resource.planChanged");
    assert_eq!(retained.unwrap(), b"new");
    assert!(history.is_empty());
}

#[test]
fn u1264_downgrade_replaces_a_newer_file_and_the_committed_journal_can_rollback() {
    let (root, directory, transaction, journal_path, mut journal) = setup();
    let next = transaction.join("next");
    fs::rename(directory.join("old.jar"), directory.join("current.jar")).unwrap();
    fs::write(directory.join("current.jar"), b"latest bytes").unwrap();
    fs::remove_file(next.join("new.jar")).unwrap();
    fs::copy(directory.join("current.jar"), next.join("current.jar")).unwrap();

    let version = |id, filename, stamp: &str| -> Version {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": "project", "game_versions": ["1.21.1"],
            "loaders": ["fabric"], "version_type": "release", "date_published": stamp,
            "files": [{
                "filename": filename, "url": "https://cdn.modrinth.com/test",
                "primary": true, "size": 1, "hashes": {"sha512": stamp}
            }]
        })).unwrap()
    };
    let locals = [LocalEntry {
        file_name: "current.jar".into(), hash: "2026-02-01T00:00:00Z".into(), enabled: true,
        version: Some(version("latest", "current.jar", "2026-02-01T00:00:00Z")),
    }];
    let pinned = crate::resources::validate_pinned_version(
        version("historical", "historic.jar", "2026-01-01T00:00:00Z"),
        "historical", "project", ResourceKind::Mod, "1.21.1", Some("fabric"),
    ).unwrap();
    let plan = actions(vec![Node { version: pinned, enabled: true }], &locals).unwrap();
    let selected = &plan[0];
    assert_eq!(selected.remove, [("current.jar".into(), locals[0].hash.clone())]);
    assert_eq!(selected.destination, "historic.jar");
    assert!(selected.keep.is_none());

    // Provider files are synthetic, but this is the actual on-disk journal
    // and the production commit/rollback pair used by installation.
    for (removed, _) in &selected.remove {
        fs::remove_file(next.join(removed)).unwrap();
    }
    fs::write(next.join(&selected.destination), b"historical bytes").unwrap();
    journal.before = inventory(&directory).unwrap();
    journal.after = inventory(&next).unwrap();
    commit_using(&directory, &transaction, &journal_path, &mut journal, |from, to| fs::rename(from, to)).unwrap();
    assert_eq!(read_journal(&journal_path, &directory).unwrap().status, "committed");
    assert!(!directory.join("current.jar").exists());
    assert_eq!(fs::read(directory.join("historic.jar")).unwrap(), b"historical bytes");
    rollback(&directory, &journal.id).unwrap();
    assert!(!directory.join("historic.jar").exists());
    assert_eq!(fs::read(directory.join("current.jar")).unwrap(), b"latest bytes");
    assert_eq!(fs::read(directory.join("unknown-user.jar")).unwrap(), b"private user jar");
    cleanup(&root);
}

#[test]
fn c1_staging_is_removed_when_install_fails_before_the_journal() {
    let root = root();
    let directory = root.join("mods");
    fs::create_dir_all(&directory).unwrap();
    let state = Arc::new(LauncherState::test_fixture(
        root.join("data"),
        crate::models::Persisted::default(),
        crate::storage::test_client(),
    ));
    // An empty directory needs no Modrinth lookup. The download then fails
    // offline at the CDN check, after the transaction folder was created.
    let selected: Version = serde_json::from_value(serde_json::json!({
        "id": "version", "project_id": "project", "game_versions": ["1.21.1"],
        "loaders": ["fabric"], "version_type": "release",
        "files": [{
            "filename": "fixture.jar", "url": "https://example.invalid/fixture.jar",
            "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}
        }]
    }))
    .unwrap();
    let error = tauri::async_runtime::block_on(install(
        &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
        ResourceKind::Mod, true, None,
    ))
    .err()
    .expect("the offline download fails");
    let history = history_root(&directory).unwrap();
    let leftovers: Vec<_> = fs::read_dir(&history)
        .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
        .unwrap_or_default();
    let live: Vec<_> = fs::read_dir(&directory).unwrap().flatten().map(|e| e.file_name()).collect();
    drop(state);
    cleanup(&root);
    assert!(error.contains("Modrinth"), "{error}");
    assert!(leftovers.is_empty(), "no journal-less copy is left: {leftovers:?}");
    assert!(
        live.iter().all(|name| name.to_string_lossy().starts_with('.')),
        "the live directory is unchanged: {live:?}"
    );
}

#[test]
fn c1_sweep_removes_only_old_unjournaled_uuid_folders() {
    let (root, directory, transaction, path, journal) = setup();
    save_journal(&path, &journal).unwrap();
    let history = history_root(&directory).unwrap();
    let orphan = history.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(orphan.join("next")).unwrap();
    fs::write(orphan.join("next/copy.jar"), b"leaked copy").unwrap();
    let retained = ["before", "rolled-forward", "interrupted", "unknown"].map(|name| {
        let dir = history.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(dir.join("next")).unwrap();
        fs::create_dir(dir.join(name)).unwrap();
        let file = dir.join(name).join("original.jar");
        fs::write(&file, b"original").unwrap();
        file
    });
    let other = history.join("not-a-transaction");
    fs::create_dir_all(&other).unwrap();
    let simple = history.join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&simple).unwrap();

    sweep_unjournaled(&history, std::time::Duration::from_secs(24 * 60 * 60));
    assert!(orphan.is_dir(), "a young folder may belong to another launcher");
    sweep_unjournaled(&history, std::time::Duration::ZERO);
    for file in retained {
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
    let kept = [transaction.is_dir(), other.is_dir(), simple.is_dir(), orphan.exists()];
    cleanup(&root);
    assert_eq!(kept, [true, true, true, false]);
}

#[test]
fn unlistable_history_blocks_launch() {
    let root = root();
    fs::create_dir_all(root.join(".launcher-resource-history")).unwrap();
    fs::write(root.join(".launcher-resource-history/mods"), b"unlistable").unwrap();
    let result = require_launch_ready(&root);
    cleanup(&root);
    assert_eq!(result.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
}

#[test]
fn c9_a_renamed_download_stays_listed_for_its_part() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/resource-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let next = root.join("next");
    fs::create_dir_all(&next).unwrap();
    let bytes = b"a verified download".to_vec();
    let key = crate::part_store::PartKey::new(
        crate::part_store::Algo::Sha1,
        &format!("{:x}", <sha1::Sha1 as sha1::Digest>::digest(&bytes)),
        bytes.len() as u64,
    )
    .unwrap();
    let store = crate::part_store::PartStore::new(root.join("parts"));
    let reuse = crate::part_store::Reuse::new(store.clone());
    let installed = next.join("mod.jar");
    let target = next.join("mod.jar.disabled");
    fs::write(&installed, &bytes).unwrap();
    reuse.add(&key, bytes.len() as u64, &installed);
    rename_staged(&installed, &target, Some(&reuse)).unwrap();
    assert_eq!(fs::read(&target).unwrap(), bytes);
    // A stage thrown away after the rename still hands the file back.
    reuse.restore();
    assert!(!target.exists());
    assert!(store.open(&key, bytes.len() as u64).unwrap().unwrap().complete());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c1_staging_is_kept_once_the_journal_is_saved() {
    let source = crate::storage::executable_source(include_str!("../resource_transactions.rs"));
    let strip = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let (_, install) = source.split_once("async fn install_from_scan(").unwrap();
    let (install, _) = install.split_once("\n}").unwrap();
    assert!(
        strip(install).contains("install_entries(state,target,name,InstallSource::Modrinth,root_destination,projects,entries,kind,progress,reuse,download,)"),
        "the Modrinth install forwards progress and reuse through install_entries"
    );
    let (_, entries) = source.split_once("pub(crate) async fn install_entries<").unwrap();
    let (entries, _) = entries.split_once("\n}").unwrap();
    assert!(
        strip(entries).contains("stage_commit_checked(state,target,name,projects,progress,reuse,"),
        "the shared install forwards progress and reuse to stage_commit"
    );
    let (_, body) = source.split_once("async fn stage_commit_checked<").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let swept = body.find("sweep_unjournaled(&root,").unwrap();
    let created = body.find("StagingDirectory::create(transaction.clone())").unwrap();
    let planned = body.find("!matches_plan(&before, &after, &next)").unwrap();
    let checked = body.find("!stage_kept_every_file(&before, &after, &inventory(&removed)?)").unwrap();
    assert!(created < planned && planned < checked);
    let saved = body.find("save_journal(&path, &journal).map(|()| held));").unwrap();
    // Verified downloads go back to their parts if the stage is thrown away.
    assert!(body.find("staged.inspect_err(|_| restore())?").unwrap() < saved);
    let preserved = body.find("owned.preserve();").unwrap();
    let commit = body.find("commit_using(").unwrap();
    assert!(swept < created && created < checked && checked < saved);
    assert!(saved < preserved && preserved < commit);
}

#[test]
fn c1_a_stage_that_lost_a_copied_file_is_not_committed() {
    let record = |name: &str, bytes: &[u8]| FileRecord {
        relative: name.into(),
        size: bytes.len() as u64,
        sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
    };
    let before = [record("a.jar", b"a"), record("b.jar", b"b")];
    // b.jar was parked under another name; the new download is extra.
    let next = [record("a.jar", b"a"), record("new.jar", b"new")];
    let parked = [record("uuid-b.jar", b"b")];
    assert!(stage_kept_every_file(&before, &next, &parked));
    assert!(!stage_kept_every_file(&before, &next, &[]), "b.jar vanished");
    assert!(!stage_kept_every_file(&before, &[], &[]), "the whole copy vanished");
    assert!(stage_kept_every_file(&[], &[], &[]), "an empty directory has nothing to keep");
}

#[test]
fn audit_b_stage_keeps_duplicate_content_at_different_paths_as_two_files() {
    let record = |name: &str, bytes: &[u8]| FileRecord {
        relative: name.into(),
        size: bytes.len() as u64,
        sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
    };
    let before = [record("a.jar", b"same"), record("b.jar", b"same")];
    let one_kept = [record("a.jar", b"same")];
    assert!(
        !stage_kept_every_file(&before, &one_kept, &[]),
        "two paths with identical content are two files"
    );
    let both_kept = [record("a.jar", b"same"), record("b.jar", b"same")];
    assert!(stage_kept_every_file(&before, &both_kept, &[]));
}

#[test]
fn modrinth_replacement_only_removes_the_selected_enabled_state() {
    let locals = [true, false].map(|enabled| LocalEntry {
        file_name: if enabled { "old.jar" } else { "old.jar.disabled" }.into(),
        hash: "old".into(),
        enabled,
        version: Some(chain_version("project", None)),
    });
    for old in &locals {
        let node = Node { version: chain_version("project", None), enabled: old.enabled };
        let plan = actions(vec![node], &locals).unwrap();
        assert_eq!(plan[0].remove, [(old.file_name.clone(), old.hash.clone())]);
    }
}

#[test]
fn modrinth_disabled_download_cannot_borrow_a_dependency_name() {
    let dependency = Node { version: chain_version("dependency", None), enabled: true };
    let mut disabled = Node { version: chain_version("root", None), enabled: false };
    disabled.version.files[0].filename = "Dependency.jar".into();
    for plan in [
        vec![dependency.clone(), disabled.clone()],
        vec![disabled, dependency],
    ] {
        assert!(actions(plan, &[]).is_err());
    }
}

#[test]
fn modrinth_disabled_update_checks_conflicts_with_the_preserved_enabled_copy() {
    let root = root();
    let state = LauncherState::test_fixture(
        root.join("data"), Persisted::default(), crate::storage::test_client(),
    );
    let mut dependency = chain_version("dep", Some("root"));
    dependency.dependencies[0].dependency_type = "incompatible".into();
    let locals = [chain_version("root", None), dependency].map(|version| LocalEntry {
        file_name: version.files[0].filename.clone(),
        hash: version.files[0].hashes.sha512.clone(),
        enabled: true,
        version: Some(version),
    });
    let api = crate::storage::test_client();
    let source = ModrinthSource { state: &state, api: &api, minecraft: "1.21.1", loader: Some("fabric"), locals: &locals };
    let plan = tauri::async_runtime::block_on(resolve_dependency_plan(
        &state, &source, chain_version("root", Some("dep")), false,
        "1.21.1", Some("fabric"), ResourceKind::Mod,
    ));
    drop(state);
    cleanup(&root);
    assert!(plan.err().unwrap().starts_with(crate::errors::RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX));
}

#[test]
fn follow_c34_modrinth_refuses_unplanned_duplicates_in_the_remaining_stage() {
    use std::io::Write;
    for known in [false, true] {
        let holder = crate::staging::StagingDirectory::create(root()).unwrap();
        let directory = holder.path().join("mods");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("bundle.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"[[mods]]\nmodId='alpha'\n[[mods]]\nmodId='beta'\n").unwrap();
        drop(zip.finish().unwrap());
        let local = LocalEntry {
            file_name: "bundle.jar".into(), hash: file_sha512(&path).unwrap(), enabled: true,
            version: known.then(|| chain_version("bundle", None)),
        };
        let node = Node { version: chain_version("beta", None), enabled: true };
        let plan = actions(vec![node], &[local]).unwrap().pop().unwrap();
        assert!(plan.remove.is_empty() && plan.keep.is_none());
        let state = Arc::new(LauncherState::test_fixture(
            holder.path().join("data"), Persisted::default(), crate::storage::test_client(),
        ));
        let entries = vec![InstallEntry {
            source: (), destination: plan.destination, verify: |_, path| Ok(path.is_file()),
            keep: plan.keep, remove: plan.remove,
        }];
        let result = tauri::async_runtime::block_on(install_entries(
            &state, &directory, "Fixture", InstallSource::Modrinth, "beta.jar".into(),
            vec![], entries, ResourceKind::Mod, None, None,
            |_, next, _| async move {
                let path = next.join("beta.jar");
                let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
                zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(br#"{"id":"beta"}"#).unwrap();
                drop(zip.finish().unwrap());
                Ok(StagedFile { path, written: true })
            },
        ));
        let error = result.err().expect("a second enabled beta must be refused");
        assert!(error.contains("bundle.jar") && error.contains("beta"));
        assert!(path.is_file() && !directory.join("beta.jar").exists());
    }
}

#[test]
fn c34_modrinth_reuse_cannot_drop_an_id_from_the_parked_jar() {
    check_modrinth_bundle("bundle.jar", "single.jar");
    check_modrinth_bundle("bundle.jar.disabled", "single.jar.disabled");
}

fn check_modrinth_bundle(bundle: &str, single: &str) {
    use std::io::Write;
    let holder = crate::staging::StagingDirectory::create(root()).unwrap();
    let directory = holder.path().join("mods");
    fs::create_dir(&directory).unwrap();
    for (name, declarations) in [
        (bundle, "[[mods]]\nmodId='first'\n[[mods]]\nmodId='shared'\n"),
        (single, "[[mods]]\nmodId='shared'\n"),
    ] {
        let mut zip = zip::ZipWriter::new(fs::File::create(directory.join(name)).unwrap());
        zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(declarations.as_bytes()).unwrap();
        drop(zip.finish().unwrap());
    }
    let state = Arc::new(LauncherState::test_fixture(
        holder.path().join("data"), Persisted::default(), crate::storage::test_client(),
    ));
    let entries = vec![InstallEntry {
        source: (), destination: single.into(), verify: |_, path| Ok(path.is_file()),
        keep: Some(single.into()), remove: vec![(bundle.into(), file_sha512(&directory.join(bundle)).unwrap())],
    }];
    let result = tauri::async_runtime::block_on(install_entries(
        &state, &directory, "Fixture", InstallSource::Modrinth, single.into(),
        vec![], entries, ResourceKind::Mod, None, None,
        |_, _, _| async { panic!("already installed") },
    ));
    let error = crate::errors::expected(result.err().unwrap());
    assert_eq!(error.code, "resource.bundleReplacementMissing");
    assert_eq!(error.params["file"], bundle);
    assert_eq!(error.params["ids"], "first");
    assert!(directory.join(bundle).is_file());
}

#[test]
fn modrinth_stage_requires_every_destination_and_retained_file_in_place() {
    for displaced in ["manual.jar", "dependency.jar", "kept.jar"] {
        let root = root();
        let directory = root.join("mods");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("manual.jar"), b"manual").unwrap();
        fs::write(directory.join("kept.jar"), b"kept").unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.join("data"), Persisted::default(), crate::storage::test_client(),
        ));
        let entries = ["dependency.jar", "kept.jar", "root.jar"].into_iter()
            .map(|file| InstallEntry {
                source: file, destination: file.into(), verify: |_, path| Ok(path.is_file()),
                keep: (file == "kept.jar").then(|| file.into()), remove: vec![],
            }).collect();
        let result = tauri::async_runtime::block_on(install_entries(
            &state, &directory, "Fixture", InstallSource::Modrinth, "root.jar".into(),
            vec![], entries, ResourceKind::Mod, None, None,
            |file, next, removed| async move {
                if file == "root.jar" {
                    fs::rename(next.join(displaced), removed.join(displaced)).unwrap();
                }
                let path = next.join(file);
                fs::write(&path, file).unwrap();
                Ok(StagedFile { path, written: true })
            },
        ));
        let unchanged = directory.join("manual.jar").exists() && directory.join("kept.jar").exists()
            && !directory.join("root.jar").exists();
        drop(state);
        cleanup(&root);
        assert!(result.is_err() && unchanged, "{displaced}");
    }
}

#[cfg(windows)]
#[test]
fn aurora_launch_retries_locked_journals_and_refuses_unchecked_parked_resources() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, live, transaction, path, mut journal) = setup();
    journal.status = "committing".into();
    save_journal(&path, &journal).unwrap();
    let lock = || fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let held = lock();
    require_launch_ready(&root).unwrap();
    fs::rename(&live, transaction.join("before")).unwrap();
    let blocked = require_launch_ready(&root);
    drop(held);

    journal.status = "committed".into();
    save_journal(&path, &journal).unwrap();
    let released = crate::storage::with_transient_lock(lock(), || require_launch_ready(&root));
    cleanup(&root);
    assert_eq!(blocked.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
    released.unwrap();
}

#[test]
fn launch_checks_for_parked_resources_before_preparation() {
    for folder in ["mods", "resourcepacks", "shaderpacks"] {
        let (root, live, transaction, _, mut journal) = setup();
        let mut data = Persisted::default();
        data.config.game_directory = root.to_string_lossy().into_owned();
        data.config.version_isolation = false;
        let state = LauncherState::test_fixture(root.join("data"), data, crate::storage::test_client());
        let prepare = || {
            let task = state.control.reserve_launch("fixture", None).unwrap();
            tauri::async_runtime::block_on(crate::game_launch::with_launch_preparation(
                &state, &task, "fixture", None, |_| async { Ok(()) },
            ))
        };
        let directory = root.join(folder);
        let history = history_root(&directory).unwrap();
        if directory != live {
            fs::rename(&live, &directory).unwrap();
            fs::rename(transaction.parent().unwrap(), &history).unwrap();
        }
        let transaction = history.join(&journal.id);
        let path = transaction.join("journal.json");
        journal.directory = directory.to_string_lossy().into_owned();
        journal.status = "committing".into();
        save_journal(&path, &journal).unwrap();
        prepare().unwrap();
        fs::rename(&directory, transaction.join("before")).unwrap();
        let blocked = prepare();
        let original = inventory(&transaction.join("before")).unwrap();
        fs::write(&path, b"{").unwrap();
        prepare().unwrap();
        let mut foreign = journal.clone();
        foreign.id = uuid::Uuid::new_v4().to_string();
        save_journal(&path, &foreign).unwrap();
        prepare().unwrap();
        journal.status = "committed".into();
        save_journal(&path, &journal).unwrap();
        prepare().unwrap();
        fs::rename(transaction.join("next"), transaction.join("rolled-forward")).unwrap();
        let rollback = prepare();
        drop(state);
        cleanup(&root);
        assert_eq!(blocked.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED, "{folder}");
        assert_eq!(original, journal.before);
        assert_eq!(rollback.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED, "{folder}");
    }
}

#[test]
fn moved_history_recovers_locally_and_ignores_orphan_journals() {
    let (old, live, transaction, path, mut journal) = setup();
    journal.status = "committing".into();
    save_journal(&path, &journal).unwrap();
    fs::rename(&live, transaction.join("before")).unwrap();
    let moved = root();
    fs::rename(&old, &moved).unwrap();
    let directory = moved.join("mods");
    let pending = require_no_pending(&directory);
    let recovered = recover_one(&directory, &journal.id);
    let restored = inventory(&directory).unwrap();
    let orphan = moved.join(path.strip_prefix(&old).unwrap());
    fs::remove_dir_all(orphan.parent().unwrap().join("next")).unwrap();
    save_journal(&orphan, &journal).unwrap();
    let available = require_no_pending(&directory);
    let rows = history(&directory);
    cleanup(&moved);
    assert_eq!(pending.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
    assert_eq!(recovered.unwrap().status, "recovered");
    assert_eq!(restored, journal.before);
    available.unwrap();
    assert!(!rows.unwrap()[0].can_recover);
}

#[test]
fn orphaned_initial_rollback_does_not_claim_unrelated_live_files() {
    let (root, live, transaction, path, mut journal) = setup();
    journal.before_exists = false;
    journal.before.clear();
    journal.status = "rollingBack".into();
    fs::remove_dir_all(transaction.join("next")).unwrap();
    save_journal(&path, &journal).unwrap();
    let pending = require_no_pending(&live);
    let explicit = recover_one(&live, &journal.id);
    let unchanged = live.join("old.jar").is_file();
    cleanup(&root);
    pending.unwrap();
    assert!(explicit.is_err() && unchanged);
}

#[test]
fn copied_completed_history_does_not_block_new_changes() {
    let (old, live, transaction, path, mut journal) = setup();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    let copy = root();
    let directory = copy.join("mods");
    let copied_path = copy.join(path.strip_prefix(&old).unwrap());
    fs::create_dir_all(copied_path.parent().unwrap()).unwrap();
    fs::copy(&path, &copied_path).unwrap();
    let available = require_no_pending(&directory);
    let rows = history(&directory);
    cleanup(&copy);
    cleanup(&old);
    available.unwrap();
    let row = &rows.unwrap()[0];
    assert_eq!(row.status, "committed");
    assert!(!row.can_recover);
}

#[test]
fn journal_reopens_two_full_size_inventories() {
    let (root, live, _, path, mut journal) = setup();
    journal.before = (0..100_000).map(|i| FileRecord {
        relative: format!("resource-{i:05}.jar"),
        size: 1,
        sha256: "0".repeat(64),
    }).collect();
    journal.after = journal.before.clone();
    save_journal(&path, &journal).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > MAX_METADATA_BYTES as u64);
    let reopened = read_journal(&path, &live);
    cleanup(&root);
    let reopened = reopened.unwrap();
    assert_eq!(reopened.before, journal.before);
    assert_eq!(reopened.after, journal.after);
}

#[test]
fn parked_originals_block_planning_while_next_is_unavailable() {
    let (root, live, transaction, path, mut journal) = setup();
    journal.status = "parking".into();
    save_journal(&path, &journal).unwrap();
    fs::rename(&live, transaction.join("before")).unwrap();
    // Make the next lookup fail while the original is still parked.
    let next = transaction.join("next");
    let unavailable = transaction.join("unavailable");
    fs::rename(&next, &unavailable).unwrap();
    let check = require_no_pending(&live);
    fs::rename(unavailable, next).unwrap();
    recover_one(&live, &journal.id).unwrap();
    assert!(live.join("old.jar").is_file());
    cleanup(&root);
    assert_eq!(check.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
}

#[test]
fn follow_c12_exit_while_verifying_parked_changes_is_recoverable() {
    let (root, live, transaction, path, mut journal) = setup();
    let exited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
            fs::write(from.join("user.jar"), b"external").unwrap();
            rename_to_vacant(from, to)?;
            panic!("exit after parking");
        }, fs_rename)
    }));
    assert!(exited.is_err());
    fs::create_dir(&live).unwrap();
    assert!(recover_one(&live, &journal.id).is_err());
    fs::remove_dir(&live).unwrap();
    let recovered = recover_one(&live, &journal.id);
    let added = fs::read(live.join("user.jar"));
    cleanup(&root);
    assert_eq!(recovered.unwrap().status, "recovered");
    assert_eq!(added.unwrap(), b"external");
}

#[cfg(windows)]
#[test]
fn follow_c12_unreadable_parked_tree_can_be_restored_after_unlock() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, live, transaction, path, mut journal) = setup();
    let mut held = None;
    let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
        fs::write(from.join("user.jar"), b"external").unwrap();
        rename_to_vacant(from, to)?;
        fs::create_dir(from).unwrap();
        held = Some(fs::OpenOptions::new().read(true).share_mode(0).open(to.join("user.jar")).unwrap());
        Ok(())
    }, fs_rename);
    assert!(error.is_err());
    drop(held);
    fs::remove_dir(&live).unwrap();
    let recovered = recover_one(&live, &journal.id);
    let added = fs::read(live.join("user.jar"));
    cleanup(&root);
    assert_eq!(recovered.unwrap().status, "recovered");
    assert_eq!(added.unwrap(), b"external");
}

#[test]
fn c12_a_file_added_after_the_check_stops_the_commit_and_stays_live() {
    let (root, live, transaction, path, mut journal) = setup();
    // Another launcher adds a file after the final check, just before the live tree moves.
    let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
        fs::write(from.join("user.jar"), b"another launcher").unwrap();
        rename_to_vacant(from, to)
    }, fs_rename);
    let added = fs::read(live.join("user.jar"));
    let old = live.join("old.jar").is_file();
    let published = live.join("new.jar").exists();
    let parked = transaction.join("before").exists();
    let saved = read_journal(&path, &live).map(|saved| saved.status);
    cleanup(&root);
    assert!(error.is_err(), "the commit stops");
    assert_eq!(added.unwrap(), b"another launcher");
    assert!(old && !published && !parked, "the live tree is put back unchanged");
    assert_eq!(journal.status, "failed");
    assert_eq!(saved.unwrap(), "failed");
}

#[test]
fn c12_a_changed_tree_that_cannot_be_put_back_stays_recoverable() {
    let (root, live, transaction, path, mut journal) = setup();
    let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
        fs::write(from.join("user.jar"), b"another launcher").unwrap();
        rename_to_vacant(from, to)?;
        // Something takes the live name before the tree can go back.
        fs::create_dir(from).unwrap();
        Ok(())
    }, fs_rename);
    let published = live.join("new.jar").exists();
    fs::remove_dir(&live).unwrap();
    let recovered = recover_one(&live, &journal.id);
    let added = fs::read(live.join("user.jar"));
    let old = live.join("old.jar").is_file();
    cleanup(&root);
    assert!(error.is_err() && !published);
    assert_eq!(journal.status, "recoveryRequired");
    assert_eq!(recovered.unwrap().status, "recovered");
    assert_eq!(added.unwrap(), b"another launcher");
    assert!(old);
}

#[test]
fn real_directory_commit_and_rollback_preserve_unknown_jars() {
    let (root, directory, transaction, path, mut journal) = setup();
    commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
        fs::rename(a, b)
    })
    .unwrap();
    assert!(directory.join("new.jar").is_file());
    assert!(!directory.join("old.jar").exists());
    assert_eq!(
        fs::read(directory.join("unknown-user.jar")).unwrap(),
        b"private user jar"
    );
    rollback(&directory, &journal.id).unwrap();
    assert!(directory.join("old.jar").is_file());
    assert!(!directory.join("new.jar").exists());
    assert_eq!(
        fs::read(directory.join("unknown-user.jar")).unwrap(),
        b"private user jar"
    );
    cleanup(&root);
}
#[test]
fn h05_aborted_preflight_closes_the_journal_and_leaves_writers_unblocked() {
    for (case, expected) in [
        ("live-changed", "原资源目录发生变化"),
        ("stage-changed", "暂存目录校验失败"),
        ("before-exists", "事务备份目录已存在"),
    ] {
        let (root, live, transaction, path, mut journal) = setup();
        save_journal(&path, &journal).unwrap();
        assert!(require_no_pending(&live).is_err(), "a crashed staged transaction is recoverable");
        match case {
            "live-changed" => fs::write(live.join("user-edit.jar"), b"user change").unwrap(),
            "stage-changed" => fs::remove_file(transaction.join("next/new.jar")).unwrap(),
            "before-exists" => fs::create_dir(transaction.join("before")).unwrap(),
            _ => unreachable!(),
        }
        let original_files = inventory(&live).unwrap();
        let err = commit_using(&live, &transaction, &path, &mut journal, |_, _| {
            panic!("preflight failure must not reach publication")
        }).unwrap_err();
        let after = inventory(&live).unwrap();
        let persisted = read_journal(&path, &live).unwrap();
        let pending = require_no_pending(&live);
        cleanup(&root);
        assert!(err.contains(expected), "{case}: {err}");
        assert_eq!(after, original_files, "{case}");
        assert_eq!(persisted.status, "failed", "{case}");
        assert!(pending.is_ok(), "{case}: {pending:?}");
    }
}

#[test]
fn publishing_failure_restores_the_complete_original_directory() {
    let (root, directory, transaction, path, mut journal) = setup();
    assert!(
        commit_using(&directory, &transaction, &path, &mut journal, |_, _| Err(
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated publish failure"
            )
        ))
        .is_err()
    );
    assert!(directory.join("old.jar").is_file());
    assert!(!directory.join("new.jar").exists());
    assert_eq!(
        fs::read(directory.join("unknown-user.jar")).unwrap(),
        b"private user jar"
    );
    cleanup(&root);
}
#[test]
fn aurora_undo_retries_failed_compensation_without_losing_late_edits() {
    let (root, live, transaction, path, mut journal) = setup();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();
    let result = recover_one_using(&live, &journal.id, |from, to| {
        if from != live { return Err("Aurora obstruction".into()); }
        fs::write(live.join("Aurora.jar"), b"late").unwrap();
        rename_to_vacant(from, to)
    }, save_journal);
    assert_eq!(result.err().unwrap().code, crate::errors::RESOURCE_RECOVERY_INCOMPLETE);
    assert!(require_launch_ready(&root).is_err());
    let parked = transaction.join("rolled-forward/Aurora.jar");
    fs::write(&parked, b"later").unwrap();
    assert_eq!(recover_one(&live, &journal.id).err().unwrap().code, crate::errors::RESOURCE_RECOVERY_CONFLICT);
    let failure = rollback(&live, &journal.id).err().unwrap();
    assert_eq!(expected(failure).code, crate::errors::RESOURCE_RECOVERY_CONFLICT);
    fs::write(&parked, b"late").unwrap();
    let recovered = recover_one(&live, &journal.id).unwrap();
    assert_eq!(recovered.status, "committed");
    assert_eq!(fs::read(live.join("Aurora.jar")).unwrap(), b"late");
    assert!(live.join("new.jar").exists());
    assert!(transaction.join("before/old.jar").exists());
    require_launch_ready(&root).unwrap();
    cleanup(&root);
}

#[test]
fn aurora_undo_handles_an_interrupted_compensation_write() {
    for fail_on_marker in [true, false] {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        journal.status = "rollingBack".into();
        save_journal(&path, &journal).unwrap();
        let result = recover_one_using(&live, &journal.id, |from, to| {
            if from == live { fs::write(live.join("Aurora.jar"), b"late").unwrap(); }
            rename_to_vacant(from, to)
        }, |path, row| {
            if row.returning_inventory.is_some() == fail_on_marker {
                return Err("Aurora write interrupted".into());
            }
            save_journal(path, row)
        });
        if fail_on_marker {
            assert_eq!(result.err().unwrap().code, crate::errors::RESOURCE_RECOVERY_CONFLICT);
        } else {
            assert_eq!(result.err().unwrap().code, crate::errors::RESOURCE_RECOVERY_INCOMPLETE);
            assert_eq!(recover_one(&live, &journal.id).unwrap().status, "committed");
        }
        assert_eq!(read_journal(&path, &live).unwrap().status, "committed");
        assert_eq!(fs::read(live.join("Aurora.jar")).unwrap(), b"late");
        cleanup(&root);
    }
}

#[test]
fn aurora_undo_conflict_keeps_its_command_error_code() {
    for code in [crate::errors::RESOURCE_RECOVERY_CONFLICT, crate::errors::RESOURCE_RECOVERY_INCOMPLETE] {
        assert_eq!(expected(code).code, code);
    }
}

#[test]
fn aurora_undo_rechecks_the_folder_after_parking_it() {
    let (root, live, transaction, path, mut journal) = setup();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();
    let result = recover_one_using(&live, &journal.id, |from, to| {
        if from == live {
            fs::write(live.join("Aurora.jar"), b"late").unwrap();
        }
        rename_to_vacant(from, to)
    }, save_journal);
    assert_eq!(result.err().unwrap().code, crate::errors::RESOURCE_RECOVERY_CONFLICT);
    assert_eq!(fs::read(live.join("Aurora.jar")).unwrap(), b"late");
    assert_eq!(read_journal(&path, &live).unwrap().status, "committed");
    assert!(live.join("new.jar").exists());
    assert!(transaction.join("before/old.jar").exists());
    assert!(!transaction.join("rolled-forward").exists());
    cleanup(&root);
}

#[test]
fn rollback_never_discards_files_added_after_an_update() {
    let (root, directory, transaction, path, mut journal) = setup();
    commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
        fs::rename(a, b)
    })
    .unwrap();
    fs::write(directory.join("another-user.jar"), b"later user data").unwrap();
    assert!(rollback(&directory, &journal.id).is_err());
    assert_eq!(
        fs::read(directory.join("another-user.jar")).unwrap(),
        b"later user data"
    );
    cleanup(&root);
}
#[cfg(windows)]
#[test]
fn occupied_directory_leaves_rollback_retryable() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, directory, transaction, path, mut journal) = setup();
    commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
        fs::rename(a, b)
    })
    .unwrap();
    let occupied = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x3)
        .open(directory.join("unknown-user.jar"))
        .unwrap();
    assert!(rollback(&directory, &journal.id).is_err());
    drop(occupied);
    assert!(directory.join("new.jar").is_file());
    rollback(&directory, &journal.id).unwrap();
    assert!(directory.join("old.jar").is_file());
    cleanup(&root);
}
#[test]
fn interrupted_commit_recovers_at_each_persisted_boundary() {
    for (marker, point) in [
        ("staged", 0),
        ("committing", 0),
        ("committing", 1),
        ("committing", 2),
        ("committing", 3),
        ("committing", 4),
        ("recoveryRequired", 1),
        ("recoveryRequired", 5),
    ] {
        let (root, live, transaction, path, mut journal) = setup();
        if point >= 1 {
            fs::rename(&live, transaction.join("before")).unwrap();
        }
        if (2..=5).contains(&point) {
            fs::rename(transaction.join("next"), &live).unwrap();
        }
        if (3..=5).contains(&point) {
            let saved_after = if point == 5 {
                "uncommitted"
            } else {
                "interrupted"
            };
            fs::rename(&live, transaction.join(saved_after)).unwrap();
        }
        if point == 4 {
            fs::rename(transaction.join("before"), &live).unwrap();
        }
        journal.status = marker.into();
        save_journal(&path, &journal).unwrap();
        recover(&live).unwrap_or_else(|error| panic!("{marker}/{point}: {error}"));
        assert_eq!(
            inventory(&live).unwrap(),
            journal.before,
            "{marker}/{point}"
        );
        assert_eq!(
            read_journal(&path, &live).unwrap().status,
            "recovered",
            "{marker}/{point}"
        );
        let preserved = match point {
            0 | 1 => transaction.join("next"),
            2..=4 => transaction.join("interrupted"),
            _ => transaction.join("uncommitted"),
        };
        assert_eq!(
            inventory(&preserved).unwrap(),
            journal.after,
            "{marker}/{point}"
        );
        recover(&live).unwrap();
        assert_eq!(inventory(&live).unwrap(), journal.before);
        assert_eq!(inventory(&preserved).unwrap(), journal.after);
        cleanup(&root);
    }
}

#[test]
fn interrupted_rollback_completes_without_losing_either_copy() {
    for (point, marker) in [
        (0, "rollingBack"),
        (1, "rollingBack"),
        (2, "rollingBack"),
        (1, "committed"), // Legacy: the attempt to return rolled-forward also failed.
    ] {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        if point >= 1 {
            fs::rename(&live, transaction.join("rolled-forward")).unwrap();
        }
        if point >= 2 {
            fs::rename(transaction.join("before"), &live).unwrap();
        }
        journal.status = marker.into();
        save_journal(&path, &journal).unwrap();
        for _ in 0..2 {
            recover(&live).unwrap_or_else(|error| panic!("rollback {marker}/{point}: {error}"));
            assert_eq!(read_journal(&path, &live).unwrap().status, "rolledBack");
            assert_eq!(inventory(&live).unwrap(), journal.before);
            assert_eq!(
                inventory(&transaction.join("rolled-forward")).unwrap(),
                journal.after
            );
        }
        cleanup(&root);
    }
}

#[test]
fn aurora_undo_recovers_an_empty_original_omitted_by_a_zip() {
    let (root, live, transaction, path, mut journal) = setup();
    fs::remove_file(live.join("old.jar")).unwrap();
    fs::remove_file(live.join("unknown-user.jar")).unwrap();
    journal.before.clear();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();
    fs::rename(&live, transaction.join("rolled-forward")).unwrap();
    fs::remove_dir(transaction.join("before")).unwrap();
    recover_one(&live, &journal.id).unwrap();
    assert_eq!(snapshot(&live).unwrap(), Some(vec![]));
    assert_eq!(read_journal(&path, &live).unwrap().status, "rolledBack");
    cleanup(&root);
}

#[test]
fn empty_before_is_not_treated_as_a_missing_backup() {
    let (root, live, transaction, path, mut journal) = setup();
    fs::remove_file(live.join("old.jar")).unwrap();
    fs::remove_file(live.join("unknown-user.jar")).unwrap();
    journal.before.clear();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    fs::remove_dir(transaction.join("before")).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();

    assert!(recover_one(&live, &journal.id).is_err());
    assert!(!history(&live).unwrap()[0].can_recover);
    require_no_pending(&live).unwrap();
    assert_eq!(inventory(&live).unwrap(), journal.after);
    assert!(!transaction.join("rolled-forward").exists());
    cleanup(&root);
}

#[test]
fn interrupted_initial_install_preserves_absence_but_initial_rollback_creates_empty_live() {
    for (marker, point) in [
        ("committing", 0),
        ("committing", 1),
        ("rollingBack", 1),
        ("rollingBack", 2),
    ] {
        let (root, live, transaction, path, mut journal) = setup();
        fs::remove_file(live.join("old.jar")).unwrap();
        fs::remove_file(live.join("unknown-user.jar")).unwrap();
        fs::remove_dir(&live).unwrap();
        journal.before_exists = false;
        journal.before.clear();
        journal.status = marker.into();
        if point >= 1 {
            fs::rename(transaction.join("next"), &live).unwrap();
        }
        if marker == "rollingBack" {
            fs::rename(&live, transaction.join("rolled-forward")).unwrap();
            if point == 2 {
                fs::create_dir(&live).unwrap();
            }
        }
        save_journal(&path, &journal).unwrap();
        let rollback = marker == "rollingBack";
        for _ in 0..2 {
            recover(&live).unwrap();
            assert_eq!(live.is_dir(), rollback);
            assert_eq!(
                read_journal(&path, &live).unwrap().status,
                if rollback { "rolledBack" } else { "recovered" }
            );
            let preserved = if rollback {
                "rolled-forward"
            } else if point == 0 {
                "next"
            } else {
                "interrupted"
            };
            assert_eq!(
                inventory(&transaction.join(preserved)).unwrap(),
                journal.after
            );
        }
        cleanup(&root);
    }
}

#[test]
fn recovery_checks_backup_before_moving_live_and_queries_never_restore() {
    let (root, live, transaction, path, mut journal) = setup();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    journal.status = "committing".into();
    save_journal(&path, &journal).unwrap();
    let rows = history(&live).unwrap();
    assert_eq!(rows[0].status, "committing");
    assert_eq!(inventory(&live).unwrap(), journal.after);
    assert_eq!(
        inventory(&transaction.join("before")).unwrap(),
        journal.before
    );

    fs::write(transaction.join("before/old.jar"), b"changed").unwrap();
    assert!(recover(&live).is_err());
    assert_eq!(inventory(&live).unwrap(), journal.after);
    assert_eq!(
        fs::read(transaction.join("before/old.jar")).unwrap(),
        b"changed"
    );
    assert!(!transaction.join("interrupted").exists());
    assert_eq!(read_journal(&path, &live).unwrap().status, "committing");
    cleanup(&root);
}

#[test]
fn recovery_never_replaces_current_files_when_snapshots_disagree() {
    for point in [
        "occupied-interrupted",
        "changed-live",
        "corrupt-forward",
        "bad-state",
    ] {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        journal.status = match point {
            "corrupt-forward" => "rollingBack",
            "bad-state" => "unrecognized",
            _ => "committing",
        }
        .into();
        match point {
            "occupied-interrupted" => {
                fs::create_dir(transaction.join("interrupted")).unwrap();
                fs::write(transaction.join("interrupted/other.jar"), b"unrelated").unwrap();
            }
            "changed-live" => fs::write(live.join("later.jar"), b"independent").unwrap(),
            "corrupt-forward" => {
                fs::create_dir(transaction.join("rolled-forward")).unwrap();
                fs::write(transaction.join("rolled-forward/new.jar"), b"corrupt").unwrap();
            }
            _ => {}
        }
        save_journal(&path, &journal).unwrap();
        let active = inventory(&live).unwrap();
        let backups = inventory(&transaction.join("before")).unwrap();
        assert!(recover(&live).is_err(), "{point}");
        assert_eq!(inventory(&live).unwrap(), active, "{point}");
        assert_eq!(
            inventory(&transaction.join("before")).unwrap(),
            backups,
            "{point}"
        );
        assert_eq!(
            read_journal(&path, &live).unwrap().status,
            journal.status,
            "{point}"
        );
        cleanup(&root);
    }
}

#[test]
fn direct_writers_guard_recovery_before_creating_or_downloading_resources() {
    let local = include_str!("../local_import.rs")
        .split_once("pub async fn import_local_resources(")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    let curseforge = include_str!("../curseforge.rs")
        .split_once("pub(crate) async fn install_curseforge(")
        .unwrap()
        .1
        .split_once("#[cfg(test)]")
        .unwrap()
        .0;
    for (command, body, acquire, target, side_effect) in [
        (
            "local",
            local,
            "let _guard = state.operation.lock().await;",
            "let directory = safe_join(&root, folder)?",
            "plan_local_imports(&root, &paths, &resource_type)?",
        ),
        (
            "CurseForge",
            curseforge,
            "with_reserved_resource_task",
            "crate::resource_catalog::resource_target(state",
            "let key = service_key(state)?",
        ),
    ] {
        let body = &crate::storage::executable_source(body);
        let guarded = body.find("require_no_pending(").expect(command);
        assert!(
            body.find(acquire).unwrap() < guarded,
            "{command}"
        );
        assert!(body.find(target).unwrap() < guarded, "{command}");
        assert!(guarded < body.find(side_effect).unwrap(), "{command}");
    }
}

#[test]
fn interrupted_io_after_displacing_live_is_retryable_and_not_reported_as_conflict() {
    for commit_marker_failure in [false, true] {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        journal.status = "committing".into();
        save_journal(&path, &journal).unwrap();

        let error = recover_one_using(
            &live,
            &journal.id,
            |from, to| {
                if !commit_marker_failure && to == live {
                    return Err("injected interruption before second rename".into());
                }
                rename_to_vacant(from, to)
            },
            |_, _| Err("injected interruption before terminal journal marker".into()),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "resource.recoveryIncomplete");
        assert_eq!(read_journal(&path, &live).unwrap().status, "committing");
        let original_location = if commit_marker_failure {
            live.clone()
        } else {
            assert!(!live.exists());
            transaction.join("before")
        };
        assert_eq!(inventory(&original_location).unwrap(), journal.before);
        let preserved = transaction.join("interrupted");
        assert_eq!(inventory(&preserved).unwrap(), journal.after);

        for _ in 0..2 {
            assert_eq!(recover_one(&live, &journal.id).unwrap().status, "recovered");
            assert_eq!(inventory(&live).unwrap(), journal.before);
            assert_eq!(inventory(&preserved).unwrap(), journal.after);
        }
        cleanup(&root);
    }
}

#[test]
fn explicit_recovery_of_an_ordinary_committed_row_is_not_a_false_success() {
    let (root, live, transaction, path, mut journal) = setup();
    commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
    let error = recover_one(&live, &journal.id).err().unwrap();
    assert_eq!(error.code, "resource.recoveryNotNeeded");
    assert_eq!(inventory(&live).unwrap(), journal.after);
    assert_eq!(
        inventory(&transaction.join("before")).unwrap(),
        journal.before
    );
    cleanup(&root);
}

fn fs_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

fn chain_version(id: &str, dependency: Option<&str>) -> Version {
    let mut value = serde_json::json!({
        "id": format!("{id}-version"),
        "project_id": id,
        "game_versions": ["1.21.1"],
        "loaders": ["fabric"],
        "version_type": "release",
        "files": [{
            "filename": format!("{id}.jar"),
            "url": "https://cdn.modrinth.com/fixture",
            "primary": true,
            "size": 1,
            "hashes": {"sha512": "a".repeat(128)},
        }],
    });
    if let Some(dependency) = dependency {
        value["dependencies"] = serde_json::json!([{
            "dependency_type": "required",
            "project_id": dependency,
        }]);
    }
    serde_json::from_value(value).unwrap()
}

struct ChainSource {
    requests: std::sync::atomic::AtomicUsize,
}

impl DependencySource for ChainSource {
    async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
        self.requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let index: usize = project
            .strip_prefix('p')
            .and_then(|value| value.parse().ok())
            .ok_or("bad chain project")?;
        Ok(RequiredResolution::Versions(vec![chain_version(
            &format!("p{index}"),
            Some(&format!("p{}", index + 1)),
        )]))
    }

    async fn pinned_version(&self, _: Option<&str>, _: &str) -> Result<Version, String> {
        Err("unused".into())
    }

    fn installed(&self, _: &str) -> Vec<Version> {
        Vec::new()
    }
}

#[test]
fn a_required_dependency_chain_deeper_than_the_limit_is_rejected() {
    let root = root();
    fs::create_dir_all(&root).unwrap();
    let state = LauncherState::test_fixture(
        root.join("data"),
        crate::models::Persisted::default(),
        crate::storage::test_client(),
    );
    let source = ChainSource {
        requests: std::sync::atomic::AtomicUsize::new(0),
    };
    let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
        &state,
        &source,
        chain_version("p0", Some("p1")),
        true,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    )) {
        Ok(_) => panic!("a 17-level chain must be rejected"),
        Err(error) => error,
    };
    assert!(error.contains("16 层"), "{error}");
    assert_eq!(
        source.requests.load(std::sync::atomic::Ordering::SeqCst),
        MAX_DEPENDENCY_DEPTH,
        "depth 17 must be rejected before fetching"
    );
    drop(state);
    cleanup(&root);
}

#[test]
fn circular_required_dependencies_are_rejected() {
    let graph = HashMap::from([
        ("a".into(), vec!["b".into()]),
        ("b".into(), vec!["a".into()]),
    ]);
    assert!(check_cycle(&graph).is_err());
}

struct FanoutSource {
    requests: std::sync::atomic::AtomicUsize,
    second_wave_for: Option<String>,
    second_wave_count: usize,
}

impl DependencySource for FanoutSource {
    async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
        self.requests
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut deps = Vec::new();
        if self.second_wave_for.as_deref() == Some(project) {
            for index in 0..self.second_wave_count {
                deps.push(serde_json::json!({
                    "dependency_type": "required",
                    "project_id": format!("b{index}"),
                }));
            }
        }
        let version: Version = serde_json::from_value(serde_json::json!({
            "id": format!("{project}-v1"),
            "project_id": project,
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "version_type": "release",
            "dependencies": deps,
            "files": [{
                "filename": format!("{project}.jar"),
                "url": "https://cdn.modrinth.com/fixture",
                "primary": true,
                "size": 1,
                "hashes": {"sha512": "a".repeat(128)},
            }],
        }))
        .unwrap();
        Ok(RequiredResolution::Versions(vec![version]))
    }

    async fn pinned_version(&self, _: Option<&str>, _: &str) -> Result<Version, String> {
        Err("unused".into())
    }

    fn installed(&self, _: &str) -> Vec<Version> {
        Vec::new()
    }
}

#[test]
fn project_cap_is_enforced_before_fetching_including_queued_nodes() {
    let root = root();
    fs::create_dir_all(&root).unwrap();
    let state = LauncherState::test_fixture(
        root.join("data"),
        crate::models::Persisted::default(),
        crate::storage::test_client(),
    );
    // 1) A single root with 80 required dependencies stops before fetching any of them.
    let wide_deps: Vec<_> = (0..80)
        .map(|index| serde_json::json!({"dependency_type": "required", "project_id": format!("d{index}")}))
        .collect();
    let wide_root: Version = serde_json::from_value(serde_json::json!({
        "id": "root-v1", "project_id": "root", "game_versions": ["1.21.1"],
        "loaders": ["fabric"], "version_type": "release", "dependencies": wide_deps,
        "files": [{"filename": "root.jar", "url": "https://cdn.modrinth.com/fixture", "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}}],
    }))
    .unwrap();
    let source = FanoutSource {
        requests: std::sync::atomic::AtomicUsize::new(0),
        second_wave_for: None,
        second_wave_count: 0,
    };
    let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
        &state,
        &source,
        wide_root,
        true,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    )) {
        Ok(_) => panic!("80 required dependencies must be rejected"),
        Err(error) => error,
    };
    assert_eq!(crate::errors::expected(error).code, "resource.dependencyLimit");
    assert_eq!(
        source.requests.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "cap must stop before issuing any dependency fetch"
    );

    // 2) Root queues 40 projects; the first queued node declares 30 more (41 + 30 > 64).
    // Counting queued nodes stops before fetching any of the 30 extra projects.
    let first_wave: Vec<_> = (0..40)
        .map(|index| serde_json::json!({"dependency_type": "required", "project_id": format!("a{index}")}))
        .collect();
    let queued_root: Version = serde_json::from_value(serde_json::json!({
        "id": "root-v1", "project_id": "root", "game_versions": ["1.21.1"],
        "loaders": ["fabric"], "version_type": "release", "dependencies": first_wave,
        "files": [{"filename": "root.jar", "url": "https://cdn.modrinth.com/fixture", "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}}],
    }))
    .unwrap();
    let queued_source = FanoutSource {
        requests: std::sync::atomic::AtomicUsize::new(0),
        second_wave_for: Some("a0".into()),
        second_wave_count: 30,
    };
    let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
        &state,
        &queued_source,
        queued_root,
        true,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    )) {
        Ok(_) => panic!("41 queued + 30 new must exceed the 64-project cap"),
        Err(error) => error,
    };
    assert_eq!(crate::errors::expected(error).code, "resource.dependencyLimit");
    assert_eq!(
        queued_source
            .requests
            .load(std::sync::atomic::Ordering::SeqCst),
        40,
        "none of the 30 second-wave dependencies may be fetched once queued nodes already leave too few slots"
    );
    drop(state);
    cleanup(&root);
}

#[test]
fn modrinth_incompatible_pinned_version_with_mismatched_project_behaves_as_before() {
    struct MismatchedPinnedSource {
        installed_project_b: Option<Version>,
    }
    impl DependencySource for MismatchedPinnedSource {
        async fn resolve_required(&self, _: &str) -> Result<RequiredResolution, String> {
            Err("unused".into())
        }
        async fn pinned_version(
            &self,
            project: Option<&str>,
            version: &str,
        ) -> Result<Version, String> {
            let real: Version = serde_json::from_value(serde_json::json!({
                "id": version,
                "project_id": "project-b",
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "version_type": "release",
                "files": [{
                    "filename": "project-b.jar",
                    "url": "https://cdn.modrinth.com/fixture",
                    "primary": true,
                    "size": 1,
                    "hashes": {"sha512": "b".repeat(128)},
                }],
            }))
            .unwrap();
            // Mirror ModrinthSource::pinned_version's consistency check.
            if project.is_some_and(|expected| expected != real.project_id) {
                return Err("固定前置版本与项目标识不一致".into());
            }
            Ok(real)
        }
        fn installed(&self, project: &str) -> Vec<Version> {
            self.installed_project_b
                .iter()
                .filter(|version| version.project_id == project)
                .cloned()
                .collect()
        }
    }
    let root = root();
    fs::create_dir_all(&root).unwrap();
    let state = LauncherState::test_fixture(
        root.join("data"),
        crate::models::Persisted::default(),
        crate::storage::test_client(),
    );
    let selected: Version = serde_json::from_value(serde_json::json!({
        "id": "root-v1",
        "project_id": "root",
        "game_versions": ["1.21.1"],
        "loaders": ["fabric"],
        "version_type": "release",
        "dependencies": [{
            "dependency_type": "incompatible",
            "project_id": "project-a",
            "version_id": "pinned-b-v1",
        }],
        "files": [{
            "filename": "root.jar",
            "url": "https://cdn.modrinth.com/fixture",
            "primary": true,
            "size": 1,
            "hashes": {"sha512": "a".repeat(128)},
        }],
    }))
    .unwrap();

    // When pinned-b-v1 is NOT installed, the inconsistent project_id on an
    // incompatible relation must not fail the install.
    let ok = tauri::async_runtime::block_on(resolve_dependency_plan(
        &state,
        &MismatchedPinnedSource {
            installed_project_b: None,
        },
        selected.clone(),
        true,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    ));
    assert!(ok.is_ok(), "unexpected error: {:?}", ok.err());

    // When pinned-b-v1 IS installed (under its real project-b), it still refuses.
    let installed_b: Version = serde_json::from_value(serde_json::json!({
        "id": "pinned-b-v1",
        "project_id": "project-b",
        "game_versions": ["1.21.1"],
        "loaders": ["fabric"],
        "version_type": "release",
        "files": [{
            "filename": "project-b.jar",
            "url": "https://cdn.modrinth.com/fixture",
            "primary": true,
            "size": 1,
            "hashes": {"sha512": "b".repeat(128)},
        }],
    }))
    .unwrap();
    let err = match tauri::async_runtime::block_on(resolve_dependency_plan(
        &state,
        &MismatchedPinnedSource {
            installed_project_b: Some(installed_b),
        },
        selected,
        true,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    )) {
        Ok(_) => panic!("installed incompatible pinned version must refuse"),
        Err(error) => error,
    };
    assert_eq!(crate::errors::expected(err).code, "resource.dependencyIncompatible");
    drop(state);
    cleanup(&root);
}
