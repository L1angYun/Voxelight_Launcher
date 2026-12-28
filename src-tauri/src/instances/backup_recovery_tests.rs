use crate::{
    disk_space::available_space,
    errors::{AppError, instances::{BACKUP_CHANGED, backup_space_shortfall}},
    file_inventory::{FileRecord, collect_files, require_staged_file, verify_staged_files},
    instance_backups::{BACKUP_SPACE_RESERVE, BackupManifest, BackupWarningReason, InstanceBackup, MIB, backup_entry, backup_file_options, backup_history, backup_inner, backup_instance_for_state, backup_space_needed, discard_backup, loader_switch_backup, prune_loader_switch_backups, read_backup, require_backup_space, reusable_backup, same_instance, write_archive_controlled, write_archive_using},
    instance_conversion::{clear_conversion_journal, conversion_target_name, convert_managed_instance_inner, convert_managed_instance_using, recover_conversion_inner, recover_pending_conversions, write_conversion_journal},
    instance_export::export_zip_inner,
    instance_guards::{ConversionJournal, RESTORE_INTENT, RestoreIdentity, RestoreIntent, RestoreKind, RestorePaths, backup_folder, conversion_journal_path, intent_paths, read_conversion_journal, read_intent, require_version_available},
    instance_loader::{LoaderSwitchBackup, apply_instance_loader_update, apply_instance_loader_update_using, backup_before_loader_change, installed_loader, loader_backup_error, loader_switch_needs_backup, plan_loader_switch, record_loader_change, run_loader_switch},
    instance_pack_update::{PackStage, commit_pack_update, commit_pack_update_using, pack_update_target, stage_pack_update, stage_pack_update_using},
    instance_profiles::resolve_instance_game_version,
    instance_records::{effective_loader, profile_is_owned, remember_owned_profile, version_dependants, version_instance_id, visible_instances},
    instance_restore::{clear_intent, identify_archive, interrupted_instances, matches_original_inventory, pack_manifest_path, recover_layout, recover_restore_inner, recover_with_state, replace_registered_instance, restore_inner, restore_inner_using, restore_instance_inner, restore_target, save_intent, stage_profile, swap_instance_directory_using, write_intent, write_pack_manifest},
    instance_scan::{build_instance, build_version_instance, register_version_instance, sync_version_instances, sync_version_instances_reporting, sync_version_instances_using},
    instances::*,
    loader_switch::{owned_profile_key, recover_loader_switches},
    models::Persisted, staging::make_directory_old,
    storage::{rename_owned_directory, sha256_bytes},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::{Cursor, Read, Write}};
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn fixture_folder(prefix: &str) -> StagingDirectory {
    StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(format!("{prefix}-{}", Uuid::new_v4())),
    )
    .unwrap()
}

fn backup_manifest(id: &str, path: &Path, records: Vec<FileRecord>) -> BackupManifest {
    BackupManifest {
        format_version: 1,
        instance: Instance {
            id: id.into(),
            game_directory: path.to_string_lossy().into_owned(),
            version_id: "1.20.1".into(),
            ..Instance::default()
        },
        created_at: "2026-11-16T12:01:00Z".into(),
        files: records,
        dependencies: BTreeMap::new(),
        loader_switch: false,
    }
}

fn write_backup_manifest(folder: &Path, id: Uuid, manifest: &BackupManifest) {
    let file = fs::File::create(folder.join(format!("{id}.zip"))).unwrap();
    let mut zip = ZipWriter::new(file);
    zip.start_file("launcher-backup.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&serde_json::to_vec(manifest).unwrap())
        .unwrap();
    zip.finish().unwrap();
}

#[test]
fn clear_window_size_preserves_other_instance_settings() {
    let holder = fixture_folder("window-size");
    let state = fixture_state(holder.path(), &Instance {
        id: "test".into(), screen_width: Some(1280), screen_height: Some(720),
        max_memory_mb: Some(4096), ..Default::default()
    });
    let update = |width, clear| {
        let mut changes = Vec::new();
        window_size_changes(&mut changes, width, None, clear)?;
        state.update(|data| {
            let instance = &mut data.instances[0];
            replace_metadata(instance, &changes)?;
            Ok(instance.clone())
        })
    };
    assert!(update(Some(100), false).is_err());
    assert_eq!(update(Some(1600), false).unwrap().screen_height, Some(720));
    assert_eq!(update(None, false).unwrap().screen_width, Some(1600));
    let one = update(Some(1280), true).unwrap();
    assert_eq!((one.screen_width, one.screen_height), (Some(1280), None), "only the emptied side is cleared");
    let cleared = update(None, true).unwrap();
    assert_eq!((cleared.screen_width, cleared.screen_height), (None, None));
    let saved: Persisted = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
    let instance = &saved.instances[0];
    assert_eq!((instance.screen_width, instance.screen_height), (None, None));
    assert_eq!(instance.max_memory_mb, Some(4096));
}

fn fixture_state(root: &Path, instance: &Instance) -> LauncherState {
    let data_dir = root.join("launcher-data");
    fs::create_dir_all(&data_dir).unwrap();
    LauncherState::test_fixture(
        data_dir,
        Persisted {
            config: crate::models::Config {
                game_directory: root.join("game").to_string_lossy().into_owned(),
                ..Default::default()
            },
            instances: vec![instance.clone()],
            ..Default::default()
        },
        reqwest::Client::builder().no_proxy().build().unwrap(),
    )
}

#[test]
fn c39_failed_save_discards_the_new_icon_only() {
    let holder = fixture_folder("c39-failed");
    let record = Instance { id: "test".into(), ..Default::default() };
    let state = fixture_state(holder.path(), &record);
    let source = holder.path().join("image.png");
    fs::write(&source, b"selected").unwrap();
    let saved = save_instance_changes(&state, &record, vec![], Some(source.clone())).unwrap();
    fs::write(state.data_dir.join("state.json"), b"{}").unwrap();
    assert!(save_instance_changes(&state, &saved, vec![], Some(source.clone())).is_err());
    assert_eq!(crate::parts::file_count(state.data_dir.join("instance-icons")), 1);
    assert!(Path::new(saved.icon_path.as_ref().unwrap()).is_file() && source.is_file());
}

#[test]
fn c39_changes_reclaim_only_unreferenced_custom_icons() {
    let holder = fixture_folder("c39-changes");
    let source = holder.path().join("image.png");
    fs::write(&source, b"selected").unwrap();
    let record = Instance {
        id: "test".into(), icon_path: Some(source.to_string_lossy().into_owned()), ..Default::default()
    };
    let state = fixture_state(holder.path(), &record);
    let change = |item: &Instance| save_instance_changes(&state, item, vec![], Some(source.clone())).unwrap();
    let clear = |item: &Instance| save_instance_changes(&state, item, vec![("iconPath".into(), Value::Null)], None).unwrap();
    let first = change(&record);
    let second = change(&first);
    assert!(!Path::new(first.icon_path.as_ref().unwrap()).exists());
    let copy = Instance { id: "copy".into(), hidden: true, ..second.clone() };
    state.update(|data| { data.instances.push(copy.clone()); Ok(()) }).unwrap();
    clear(&second);
    let shared = Path::new(second.icon_path.as_ref().unwrap());
    assert!(shared.is_file());
    clear(&copy);
    assert!(!shared.exists());
    assert!(source.is_file());
}

fn with_instance_scratch(
    verify: impl FnOnce(&LauncherState, &Instance, &Path) + Send + 'static,
) {
    let root = fixture_folder("a3-scratch");
    let source = root.path().join("game/instances/source");
    let scratch = source.join(".launcher-temp/run-c6792868-d4ed-42d8-a6fc-4251c8726903");
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
    fs::create_dir_all(source.join("config/.launcher-temp")).unwrap();
    fs::write(source.join("config/.launcher-temp/preserved.txt"), b"user config").unwrap();
    fs::create_dir_all(source.join("saves/world")).unwrap();
    fs::write(source.join("saves/world/level.dat"), b"user world").unwrap();
    let instance = backup_manifest("source", &source, vec![]).instance;
    let state = fixture_state(root.path(), &instance);
    let path = root.path().to_owned();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::task::spawn_blocking(move || verify(&state, &instance, &path))
                .await
                .unwrap()
        });
    assert_eq!(fs::read(scratch.join("launcher.args")).unwrap(), b"runtime only");
}

fn assert_instance_archive_omits_runtime_scratch(path: &Path) {
    let expected = ["config/.launcher-temp/preserved.txt", "saves/world/level.dat"];
    let manifest = read_backup(path).unwrap();
    let listed = manifest
        .files
        .iter()
        .map(|record| record.relative.as_str())
        .collect::<Vec<_>>();
    assert_eq!(listed, expected, "manifest inventory");
    let mut archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut names = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(
        names,
        [expected[0], "launcher-backup.json", expected[1]],
        "ZIP member inventory"
    );
}

#[test]
fn a3_instance_backup_omits_only_top_level_launcher_scratch() {
    with_instance_scratch(|state, instance, _| {
        let archive = backup_inner(state, instance).unwrap();
        assert_instance_archive_omits_runtime_scratch(Path::new(&archive.path));
    });
}

#[test]
fn a3_personal_backup_omits_only_top_level_launcher_scratch() {
    with_instance_scratch(|state, instance, root| {
        let output = root.join("personal.zip");
        export_zip_inner(state, &instance.id, output.to_str().unwrap()).unwrap();
        assert_instance_archive_omits_runtime_scratch(&output);
    });
}

#[test]
fn completed_clone_identifies_the_new_instance() {
    let root = fixture_folder("clone-task");
    let source = root.path().join("game/instances/source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("options.txt"), b"test").unwrap();
    let mut original = backup_manifest("source", &source, vec![]).instance;
    original.last_played = Some("2026-12-01T10:00:00Z".into());
    original.last_patched_lwjgl = Some(crate::launch_files::PatchedLwjgl {
        version: "3.3.1".into(),
        sha256: "a".repeat(64),
    });
    original.failed_patched_lwjgl_sha256 = Some("a".repeat(64));
    let state = Arc::new(fixture_state(root.path(), &original));
    let copy = tokio::runtime::Runtime::new().unwrap()
        .block_on(crate::instance_creation::copy_instance_inner(&state, &original.id, Some("Pine Copy")))
        .unwrap();
    let task = &state.control.list()[0];
    assert_eq!(task.status, "completed");
    assert_eq!(task.display_target.as_deref(), Some("Pine Copy"));
    assert_ne!(copy.id, original.id);
    assert_eq!(serde_json::to_value(task).unwrap()["resultInstanceId"], copy.id);
    let saved = state.snapshot().unwrap();
    let source = instance(&saved, &original.id).unwrap();
    assert_eq!(source.last_patched_lwjgl, original.last_patched_lwjgl);
    assert_eq!(source.failed_patched_lwjgl_sha256, original.failed_patched_lwjgl_sha256);
    for clone in [instance(&saved, &copy.id).unwrap(), copy] {
        assert_eq!(clone.last_played, None);
        assert_eq!((clone.last_patched_lwjgl, clone.failed_patched_lwjgl_sha256), (None, None));
    }
}

#[test]
fn a3_clone_omits_only_top_level_launcher_scratch() {
    with_instance_scratch(|state, instance, _| {
        let cloned = clone_inner(state, &instance.id, "Cloned instance").unwrap();
        let destination = Path::new(&cloned.game_directory);
        assert!(!destination.join(".launcher-temp").exists());
        assert_eq!(
            fs::read(destination.join("config/.launcher-temp/preserved.txt")).unwrap(),
            b"user config"
        );
        assert_eq!(
            fs::read(destination.join("saves/world/level.dat")).unwrap(),
            b"user world"
        );
    });
}

#[test]
fn c3_restore_target_refuses_a_running_root() {
    let fixture = crate::state::SameRootFixture::new();
    assert!(restore_target(&fixture.state, &fixture.instance).is_ok());
    fixture.mark_running();
    let error = restore_target(&fixture.state, &fixture.instance).unwrap_err();
    assert_eq!(error.code, "instance.running");
}

#[test]
fn a4_same_root_blocks_instance_backup_personal_export_and_clone() {
    let fixture = crate::state::SameRootFixture::new();
    let original = fixture.game.join("user-option.txt");
    fs::write(&original, b"user bytes").unwrap();
    fixture.mark_running();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::task::spawn_blocking(move || {
                let output_parent = fixture.root().join("export");
                let output = output_parent.join("personal.zip");
                let export = export_zip_inner(
                    &fixture.state,
                    &fixture.instance.id,
                    output.to_str().unwrap(),
                );
                let backup = backup_inner(&fixture.state, &fixture.instance);
                let clone = clone_inner(&fixture.state, &fixture.instance.id, "New clone");
                for (name, error) in [
                    ("personal export", export.err()),
                    ("instance backup", backup.err()),
                    ("clone", clone.err()),
                ] {
                    let error = error.unwrap_or_else(|| panic!("{name} accepted a running root"));
                    assert_eq!(crate::errors::expected(error).code, "instance.running", "{name}");
                }
                assert!(!output_parent.exists());
                assert!(!fixture.state.data_dir.join("instance-backups").exists());
                let siblings = crate::parts::file_count(fixture.game.parent().unwrap());
                assert_eq!(siblings, 1, "no clone directory or temporary copy");
                assert_eq!(fs::read(original).unwrap(), b"user bytes");
            })
            .await
            .unwrap()
        });
}

#[cfg(windows)]
#[test]
fn r4_restore_refuses_the_launcher_profile_and_its_subdirectory() {
    let root = fixture_folder("r4-restore-profile");
    let profile = root.path().join("profile");
    fs::create_dir_all(profile.join("internal")).unwrap();
    for target in [profile.clone(), profile.join("internal")] {
        let instance = Instance {
            id: "restore-example".into(), version_id: "1.20.1".into(),
            game_directory: target.display().to_string(), ..Instance::default()
        };
        let state = LauncherState::test_fixture(
            profile.canonicalize().unwrap(),
            Persisted {
                config: crate::models::Config {
                    game_directory: root.path().join("game").display().to_string(),
                    ..Default::default()
                },
                instances: vec![instance.clone()],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let error = restore_target(&state, &instance).unwrap_err();
        assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("不能原地恢复")));
    }
}

#[test]
fn malformed_and_misattributed_backups_keep_the_valid_history_accessible() {
    let folder = fixture_folder("history");
    let good = Uuid::new_v4();
    let other = Uuid::new_v4();
    let broken = Uuid::new_v4();
    write_backup_manifest(
        folder.path(),
        good,
        &backup_manifest("test", folder.path(), vec![]),
    );
    write_backup_manifest(
        folder.path(),
        other,
        &backup_manifest("other", folder.path(), vec![]),
    );
    let broken_path = folder.path().join(format!("{broken}.zip"));
    fs::write(&broken_path, b"owned malformed archive").unwrap();
    let history = backup_history(folder.path(), "test").unwrap();
    assert_eq!(
        history
            .backups
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [good.to_string()]
    );
    let warnings: BTreeMap<_, _> = history
        .warnings
        .into_iter()
        .map(|warning| (warning.file_name, warning.reason))
        .collect();
    assert_eq!(
        warnings.get(&format!("{broken}.zip")),
        Some(&BackupWarningReason::Invalid)
    );
    assert_eq!(
        warnings.get(&format!("{other}.zip")),
        Some(&BackupWarningReason::WrongInstance)
    );
    assert_eq!(fs::read(&broken_path).unwrap(), b"owned malformed archive");
}

#[test]
fn low_version_restore_staging_lives_outside_versions() {
    let root = fixture_folder("restore-staging-location");
    let live = root.path().join("versions/Pack");
    fs::create_dir_all(&live).unwrap();
    let paths = RestorePaths::new(&live, Uuid::new_v4()).unwrap();
    assert!(paths.stage.starts_with(root.path().join(".voxelight-staging")));
    assert!(paths.previous.starts_with(root.path().join(".voxelight-staging")));
    assert!(!paths.stage.starts_with(root.path().join("versions")));
    assert!(!paths.previous.starts_with(root.path().join("versions")));
}

#[test]
fn n2_a_staged_publish_rejects_a_missing_or_changed_expected_file() {
    let root = fixture_folder("verify-staged");
    let stage = root.path().join("stage");
    fs::create_dir_all(stage.join("mods")).unwrap();
    fs::write(stage.join("mods/a.jar"), b"a").unwrap();
    fs::write(stage.join("mods/b.jar"), b"b").unwrap();
    let expected = collect_files(&stage).unwrap();
    verify_staged_files(&stage, &expected, None).unwrap();
    fs::remove_file(stage.join("mods/b.jar")).unwrap();
    let error = verify_staged_files(&stage, &expected, None).unwrap_err();
    assert!(error.contains("mods/b.jar"), "{error}");
    fs::write(stage.join("mods/b.jar"), b"changed").unwrap();
    assert!(verify_staged_files(&stage, &expected, None).is_err(), "changed bytes are refused too");
    fs::write(stage.join("mods/b.jar"), b"b").unwrap();
    require_staged_file(&stage, "mods/a.jar").unwrap();
    assert!(require_staged_file(&stage, "mods/missing.jar").is_err());
}

#[test]
fn audit_b_staged_publish_refuses_unexpected_extra_files() {
    let root = fixture_folder("verify-extra");
    let stage = root.path().join("stage");
    fs::create_dir_all(stage.join("mods")).unwrap();
    fs::write(stage.join("mods/a.jar"), b"a").unwrap();
    let expected = collect_files(&stage).unwrap();
    verify_staged_files(&stage, &expected, None).unwrap();
    fs::write(stage.join("unexpected.txt"), b"extra").unwrap();
    let error = verify_staged_files(&stage, &expected, None).unwrap_err();
    assert!(error.contains("unexpected.txt"), "{error}");
}

#[test]
fn staging_owns_only_its_exclusive_directory_and_can_preserve_verified_copies() {
    let root = fixture_folder("staging");
    let existing = root.path().join("existing");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("data"), b"independent").unwrap();
    assert!(StagingDirectory::create(existing.clone()).is_err());
    assert_eq!(fs::read(existing.join("data")).unwrap(), b"independent");
    let failed = root.path().join("failed");
    {
        let stage = StagingDirectory::create(failed.clone()).unwrap();
        fs::write(stage.path().join("data"), b"partial").unwrap();
    }
    assert!(!failed.exists());
    let recovery_copy = root.path().join("complete");
    {
        let mut stage = StagingDirectory::create(recovery_copy.clone()).unwrap();
        fs::write(stage.path().join("data"), b"complete").unwrap();
        stage.preserve();
    }
    assert_eq!(fs::read(recovery_copy.join("data")).unwrap(), b"complete");
    let published_from = root.path().join("old-stage-name");
    let published_to = root.path().join("published");
    {
        let mut stage = StagingDirectory::create(published_from.clone()).unwrap();
        fs::write(stage.path().join("data"), b"published").unwrap();
        stage.publish(&published_to).unwrap();
        fs::create_dir(&published_from).unwrap();
        fs::write(published_from.join("data"), b"new owner").unwrap();
    }
    assert_eq!(fs::read(published_from.join("data")).unwrap(), b"new owner");
    assert_eq!(fs::read(published_to.join("data")).unwrap(), b"published");

    // A failed publish keeps the named staging folder the error message
    // points at, with every completed file still in it.
    let kept_stage = root.path().join("kept-stage");
    let occupied = root.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    {
        let mut stage = StagingDirectory::create(kept_stage.clone()).unwrap();
        fs::write(stage.path().join("data"), b"completed").unwrap();
        assert!(stage.publish(&occupied).is_err());
    }
    assert_eq!(fs::read(kept_stage.join("data")).unwrap(), b"completed");
}

#[test]
fn recovery_move_never_replaces_even_an_empty_occupied_target() {
    let root = fixture_folder("publish");
    let source = root.path().join("source");
    let target = root.path().join("target");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(source.join("fixture"), b"source").unwrap();
    assert!(rename_owned_directory(&source, &target).is_err());
    assert!(target.is_dir() && fs::read_dir(&target).unwrap().next().is_none());
    assert!(source.join("fixture").is_file());
    fs::remove_dir(&target).unwrap();
    rename_owned_directory(&source, &target).unwrap();
    assert!(!source.exists() && target.join("fixture").is_file());
}

#[test]
fn backed_up_large_entries_emit_zip64_local_headers_with_readable_stored_data() {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("large", backup_file_options(4 * 1024 * 1024 * 1024))
        .unwrap();
    zip.write_all(b"finite stand-in for large payload").unwrap();
    zip.start_file("small", backup_file_options(32)).unwrap();
    zip.write_all(b"small payload").unwrap();
    let cursor = zip.finish().unwrap();
    let header = cursor.get_ref();
    assert_eq!(&header[0..4], b"PK\x03\x04");
    assert_eq!(&header[18..26], &[0xff; 8]);
    let mut zip = ZipArchive::new(cursor).unwrap();
    let mut entry = zip.by_name("large").unwrap();
    assert_eq!(entry.compression(), CompressionMethod::Stored);
    let mut actual = String::new();
    entry.read_to_string(&mut actual).unwrap();
    assert_eq!(actual, "finite stand-in for large payload");
    drop(entry);
    assert_eq!(
        zip.by_name("small").unwrap().compression(),
        CompressionMethod::Deflated
    );
}

fn place(path: &Path, data: &[u8]) -> Vec<FileRecord> {
    fs::create_dir(path).unwrap();
    fs::write(path.join("fixture"), data).unwrap();
    collect_files(path).unwrap()
}

#[test]
fn interrupted_restores_continue_from_each_known_directory_layout() {
    let old = b"prior instance files";
    let new = b"selected archive files";
    for step in [
        "beforeMove",
        "oldMoved",
        "newPublished",
        "newParked",
        "oldReapplied",
    ] {
        let root = fixture_folder("restore");
        let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
        let old_files = place(
            if matches!(step, "beforeMove" | "oldReapplied") {
                &paths.live
            } else {
                &paths.previous
            },
            old,
        );
        let new_files = place(
            if step == "newPublished" {
                &paths.live
            } else {
                &paths.stage
            },
            new,
        );
        recover_layout(&paths, Some(&old_files), &new_files).unwrap();
        recover_layout(&paths, Some(&old_files), &new_files).unwrap();
        assert_eq!(fs::read(paths.live.join("fixture")).unwrap(), old);
        assert_eq!(fs::read(paths.stage.join("fixture")).unwrap(), new);
        assert!(!paths.previous.exists());
    }
}

fn assert_restore_uses_backup_scope_and_preserves_runtime_scratch(step: &str) {
    fn with_scratch(root: &Path, contents: &[u8]) -> PathBuf {
        let directory = root
            .join(".launcher-temp")
            .join(format!("run-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("launcher.args"), contents).unwrap();
        directory.strip_prefix(root).unwrap().join("launcher.args")
    }
    let root = fixture_folder("restore-scratch");
    let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
    let old = if step == "beforeMove" {
        &paths.live
    } else {
        &paths.previous
    };
    place(old, b"live data");
    let old_scratch = with_scratch(old, b"live scratch");
    let original = collect_instance_files_controlled(old, None).unwrap();
    assert_eq!(original.len(), 1);

    // Legacy selected archives can include top-level scratch. Their
    // exact contents must still be verified and parked on rollback.
    let new = if step == "newPublished" {
        &paths.live
    } else {
        &paths.stage
    };
    place(new, b"legacy selected backup");
    let new_scratch = with_scratch(new, b"legacy scratch");
    let selected = collect_files(new).unwrap();
    assert_eq!(selected.len(), 2);
    {
        fs::write(new.join(&new_scratch), b"changed legacy scratch").unwrap();
        assert!(recover_layout(&paths, Some(&original), &selected).is_err());
        assert_eq!(fs::read(old.join(&old_scratch)).unwrap(), b"live scratch");
        assert_eq!(
            fs::read(new.join(&new_scratch)).unwrap(),
            b"changed legacy scratch"
        );
        fs::write(new.join(&new_scratch), b"legacy scratch").unwrap();
    }

    for _ in 0..2 {
        recover_layout(&paths, Some(&original), &selected)
            .unwrap_or_else(|error| panic!("{step}: {error}"));
    }
    assert_eq!(
        fs::read(paths.live.join(old_scratch)).unwrap(),
        b"live scratch"
    );
    assert_eq!(
        fs::read(paths.stage.join(new_scratch)).unwrap(),
        b"legacy scratch"
    );
    assert_eq!(fs::read(paths.live.join("fixture")).unwrap(), b"live data");
    assert!(!paths.previous.exists());
}

#[test]
fn interrupted_restore_recovers_before_move_with_runtime_scratch() {
    assert_restore_uses_backup_scope_and_preserves_runtime_scratch("beforeMove");
}

#[test]
fn interrupted_restore_recovers_moved_original_with_runtime_scratch() {
    assert_restore_uses_backup_scope_and_preserves_runtime_scratch("oldMoved");
}

#[test]
fn interrupted_restore_rolls_back_published_snapshot_with_runtime_scratch() {
    assert_restore_uses_backup_scope_and_preserves_runtime_scratch("newPublished");
}

#[test]
fn interrupted_restore_checks_scratch_if_legacy_original_journal_included_it() {
    let root = fixture_folder("restore-legacy-original");
    let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
    place(&paths.previous, b"legacy original");
    let scratch = paths.previous.join(".launcher-temp/legacy-file");
    fs::create_dir(scratch.parent().unwrap()).unwrap();
    fs::write(&scratch, b"legacy original scratch").unwrap();
    let original = collect_files(&paths.previous).unwrap();
    let selected = place(&paths.stage, b"selected backup");
    fs::write(&scratch, b"changed legacy original scratch").unwrap();
    assert!(recover_layout(&paths, Some(&original), &selected).is_err());
    assert!(!paths.live.exists());
    fs::write(scratch, b"legacy original scratch").unwrap();
    recover_layout(&paths, Some(&original), &selected).unwrap();
    assert_eq!(collect_files(&paths.live).unwrap(), original);
}

#[test]
fn interrupted_restore_refuses_changed_live_or_mismatched_previous_before_moving() {
    let root = fixture_folder("restore-conflict");
    let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
    let old_files = place(&paths.previous, b"original");
    let new_files = place(&paths.stage, b"restored");
    let external_files = place(&paths.live, b"independently created");
    assert!(recover_layout(&paths, Some(&old_files), &new_files).is_err());
    assert_eq!(collect_files(&paths.live).unwrap(), external_files);
    assert_eq!(collect_files(&paths.previous).unwrap(), old_files);
    rename_owned_directory(&paths.live, &root.path().join("outside-the-restore")).unwrap();
    rename_owned_directory(&paths.stage, &paths.live).unwrap();
    fs::write(paths.previous.join("fixture"), b"changed original").unwrap();
    assert!(recover_layout(&paths, Some(&old_files), &new_files).is_err());
    assert_eq!(collect_files(&paths.live).unwrap(), new_files);
    assert_eq!(
        fs::read(paths.previous.join("fixture")).unwrap(),
        b"changed original"
    );
    assert!(!paths.stage.exists());
}

#[test]
fn interrupted_restore_of_a_missing_instance_preserves_true_absence() {
    let root = fixture_folder("restore-absence");
    let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
    let selected = place(&paths.live, b"just published");
    recover_layout(&paths, None, &selected).unwrap();
    recover_layout(&paths, None, &selected).unwrap();
    assert!(!paths.live.exists());
    assert_eq!(collect_files(&paths.stage).unwrap(), selected);
    fs::create_dir(&paths.live).unwrap();
    assert!(recover_layout(&paths, None, &selected).is_err());
    assert!(paths.live.is_dir());
}

#[test]
fn interrupted_restore_intent_is_not_overwritten_and_keeps_recovery_paths() {
    let root = fixture_folder("restore-marker");
    let live = root.path().join("live");
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&live, token).unwrap();
    let original = place(&paths.previous, b"prior");
    let selected = place(&paths.stage, b"selected");
    let before = backup_manifest("test", &live, original);
    let after = backup_manifest("test", &live, selected);
    let first = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: before.instance.clone(),
        after: after.instance.clone(),
        original: Some(identify_archive(Uuid::new_v4(), &before).unwrap()),
        selected: identify_archive(Uuid::new_v4(), &after).unwrap(),
    };
    write_intent(root.path(), &first).unwrap();
    let reopened = read_intent(root.path()).unwrap().unwrap();
    let second = RestoreIntent {
        token: Uuid::new_v4(),
        ..reopened
    };
    assert!(write_intent(root.path(), &second).is_err());
    let reopened = read_intent(root.path()).unwrap().unwrap();
    assert_eq!(reopened.token, token);
    let paths = intent_paths(&reopened, &first.before, &live).unwrap();
    let error = paths.locations(&reopened).error(
        "backup.restoreRecoveryRequired",
        "detail goes to diagnostics",
    );
    assert_eq!(
        error.params["currentDirectory"],
        live.to_string_lossy().into_owned()
    );
    assert_eq!(
        error.params["previousDirectory"],
        paths.previous.to_string_lossy().into_owned()
    );
    assert_eq!(
        error.params["restoredDirectory"],
        paths.stage.to_string_lossy().into_owned()
    );
    assert_eq!(
        error.params["previousBackupId"],
        first.original.unwrap().id.to_string()
    );
}

#[test]
fn follow_c39_backup_keeps_its_custom_icon_through_replacement_and_restore() {
    let root = fixture_folder("restore-custom-icon");
    let live = root.path().join("game/instances/test");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let original = backup_manifest("test", &live, place(&live, b"data")).instance;
    let state = fixture_state(root.path(), &original);
    let image = root.path().join("source.png");
    fs::write(&image, b"old icon").unwrap();
    blocking(&runtime(), move || {
        let first = save_instance_changes(&state, &original, vec![], Some(image.clone())).unwrap();
        let backup = backup_inner(&state, &first).unwrap();
        fs::write(&image, b"new icon").unwrap();
        save_instance_changes(&state, &first, vec![], Some(image)).unwrap();
        restore_inner(&state, &first.id, &backup.id).unwrap();
        let restored = current(&state, &first.id);
        assert_eq!(fs::read(restored.icon_path.unwrap()).unwrap(), b"old icon");
    });
}

#[test]
fn follow_c39_only_the_last_backup_releases_an_unused_icon() {
    let (holder, state, instance) = loader_switch_fixture("backup-icon");
    let image = holder.path().join("source.png");
    fs::write(&image, b"icon").unwrap();
    blocking(&runtime(), move || {
        let first = save_instance_changes(&state, &instance, vec![], Some(image)).unwrap();
        let one = backup_inner(&state, &first).unwrap();
        played(&holder, 1);
        let two = loader_switch_backup(&state, &first, &|_| None).unwrap();
        save_instance_changes(&state, &first, vec![("iconPath".into(), Value::Null)], None).unwrap();
        let icon = Path::new(first.icon_path.as_ref().unwrap());
        discard_backup(&state, &one).unwrap();
        assert!(icon.is_file());
        discard_backup(&state, &two).unwrap();
        assert!(!icon.exists());
    });
}

#[test]
fn full_restore_has_previous_backup_and_original_directory() {
    let root = fixture_folder("verified-restore");
    let live = root.path().join("game").join("instances").join("test");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let before = place(&live, b"prior bytes");
    let before = backup_manifest("test", &live, before);
    let state = fixture_state(root.path(), &before.instance);
    fs::write(live.join("fixture"), b"remaining current bytes").unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let (result, state) = runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            let backup = backup_inner(&state, &before.instance).unwrap();
            fs::write(live.join("fixture"), b"user edits after backup").unwrap();
            let stage = live.join(format!("mods/.launcher-delete-{}", Uuid::new_v4()));
            fs::create_dir_all(stage.join("mods")).unwrap();
            fs::write(stage.join("mods/A.jar"), b"deleted").unwrap();
            fs::write(stage.join("delete-intent.json"), br#"{"files":[{"folder":"mods","name":"A.jar"}]}"#).unwrap();
            fs::write(stage.join("committed"), b"").unwrap();
            let result = restore_inner(&state, &before.instance.id, &backup.id).unwrap();
            assert_eq!(
                fs::read(live.join("fixture")).unwrap(),
                b"remaining current bytes"
            );
            (result, state)
        })
        .await
        .unwrap()
    });
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    let preserve = PathBuf::from(result.previous_directory.unwrap());
    assert_eq!(crate::parts::file_count(preserve.join("mods")), 0);
    assert_eq!(
        fs::read(preserve.join("fixture")).unwrap(),
        b"user edits after backup"
    );
    assert!(Path::new(&result.previous_backup.unwrap().path).is_file());
    assert!(read_intent(&backup_folder(&state, "test").unwrap())
        .unwrap()
        .is_none());
}

#[derive(Clone, Copy)]
enum PublishFailure {
    /// The stage move fails after `before` ran on the live path.
    Stage(fn(&Path)),
    /// Both moves succeed, then the registry update fails.
    Registry,
}

/// Restore with injected doubles after a real backup. The archived
/// registration differs from the live one (its name), so a rollback that
/// kept the archived registration would be visible.
fn restore_with_failing_publish(
    prefix: &str,
    failure: PublishFailure,
) -> (StagingDirectory, LauncherState, Instance, PathBuf, AppError) {
    let root = fixture_folder(prefix);
    let live = root.path().join("game").join("instances").join("test");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let before = backup_manifest("test", &live, place(&live, b"selected backup bytes"));
    let scratch = live.join(".launcher-temp/run-0f5d2f8e-5d0c-4b8e-9d55-0d1c5a3f4e21");
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
    let registered = before.instance.clone();
    let mut archived = before.instance.clone();
    archived.name = "archived title".into();
    let state = fixture_state(root.path(), &registered);
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let (state, error) = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let backup = backup_inner(&state, &archived).unwrap();
            fs::write(live.join("fixture"), b"current bytes").unwrap();
            let error = restore_inner_using(
                &state,
                "test",
                &backup.id,
                |from, to| match failure {
                    PublishFailure::Stage(before) if to.ends_with("test") => {
                        before(to);
                        Err(std::io::Error::other("injected publish failure"))
                    }
                    _ => fs::rename(from, to),
                },
                |state, current, after| match failure {
                    PublishFailure::Registry => Err("injected registry failure".into()),
                    PublishFailure::Stage(_) => replace_registered_instance(state, current, after),
                },
            )
            .err()
            .expect("the injected publish failure is reported");
            (state, error)
        })
        .await
        .unwrap()
    });
    let live = root.path().join("game/instances/test");
    (root, state, registered, live, error)
}

fn assert_rolled_back(state: &LauncherState, registered: &Instance, live: &Path, error: &AppError) {
    assert_eq!(error.code, "backup.restoreRolledBack");
    assert_eq!(error.params.get("kind"), Some(&serde_json::json!("backup")));
    assert_eq!(fs::read(live.join("fixture")).unwrap(), b"current bytes");
    assert_eq!(
        fs::read(live.join(".launcher-temp/run-0f5d2f8e-5d0c-4b8e-9d55-0d1c5a3f4e21/launcher.args")).unwrap(),
        b"runtime only"
    );
    let stage = PathBuf::from(error.params["restoredDirectory"].as_str().unwrap());
    assert_eq!(fs::read(stage.join("fixture")).unwrap(), b"selected backup bytes");
    assert!(read_intent(&backup_folder(state, "test").unwrap()).unwrap().is_none());
    let now = state.snapshot().unwrap().instances[0].clone();
    assert!(same_instance(&now, registered).unwrap(), "the live registration is kept");
    assert_eq!(now.name, registered.name);
}

#[test]
fn f1_publish_failure_rolls_back_with_real_journal_and_runtime_scratch() {
    let (_root, state, registered, live, error) =
        restore_with_failing_publish("f1-rollback", PublishFailure::Stage(|_| {}));
    assert_rolled_back(&state, &registered, &live, &error);
}

#[test]
fn f1_registry_failure_after_both_moves_rolls_back() {
    let (_root, state, registered, live, error) =
        restore_with_failing_publish("f1-registry", PublishFailure::Registry);
    assert_rolled_back(&state, &registered, &live, &error);
}

#[test]
fn f1_incomplete_rollback_is_recovered_from_the_journal_later() {
    // The double leaves an unrelated empty directory at the live name, so
    // the automatic rollback must refuse and keep the intent.
    let (_root, state, instance, live, error) = restore_with_failing_publish(
        "f1-recovery",
        PublishFailure::Stage(|live| fs::create_dir(live).unwrap()),
    );
    assert_eq!(error.code, "backup.restoreRecoveryRequired");
    let folder = backup_folder(&state, "test").unwrap();
    let intent = read_intent(&folder).unwrap().expect("the intent is kept for recovery");
    fs::remove_dir(&live).unwrap();
    let paths = intent_paths(&intent, &instance, &live).unwrap();
    recover_with_state(&state, &folder, &intent, &paths, Some(&instance)).unwrap();
    assert_eq!(fs::read(live.join("fixture")).unwrap(), b"current bytes");
    assert!(live.join(".launcher-temp").is_dir());
    assert!(read_intent(&folder).unwrap().is_none());
}

fn preserved_files(stage: &Path) -> Vec<FileRecord> {
    let mut files = collect_files(stage).unwrap();
    let marker = files.iter().position(|file| file.relative == crate::pack_staging::KEPT_STAGE_MARKER).unwrap();
    assert_eq!(files.remove(marker).size, 0);
    files
}

#[test]
fn explicit_recovery_after_published_restore_recovers_registration_and_preserves_selected_copy()
{
    let root = fixture_folder("explicit-recovery");
    let live = root.path().join("game").join("instances").join("test");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&live, token).unwrap();
    let before = backup_manifest("test", &live, place(&paths.previous, b"original files"));
    let mut after = backup_manifest(
        "test",
        &live,
        place(&paths.live, b"selected restored files"),
    );
    after.instance.name = "selected archive title".into();
    let state = fixture_state(root.path(), &after.instance);
    let folder = backup_folder(&state, "test").unwrap();
    fs::create_dir_all(&folder).unwrap();
    let original = Uuid::new_v4();
    let selected = Uuid::new_v4();
    write_backup_manifest(&folder, original, &before);
    write_backup_manifest(&folder, selected, &after);
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: before.instance.clone(),
        after: after.instance.clone(),
        original: Some(identify_archive(original, &before).unwrap()),
        selected: identify_archive(selected, &after).unwrap(),
    };
    write_intent(&folder, &intent).unwrap();
    let read_only_history = backup_history(&folder, "test").unwrap();
    assert_eq!(read_only_history.backups.len(), 2);
    assert_eq!(collect_files(&paths.live).unwrap(), after.files);
    let intent = read_intent(&folder).unwrap().unwrap();
    let result = recover_with_state(&state, &folder, &intent, &paths, Some(&after.instance)).unwrap();
    assert!(same_instance(&result.instance, &before.instance).unwrap());
    assert!(same_instance(&state.snapshot().unwrap().instances[0], &before.instance).unwrap());
    assert_eq!(result.previous_backup.unwrap().id, original.to_string());
    assert_eq!(result.preserved_directory.as_deref(), paths.stage.to_str());
    assert_eq!(collect_files(&paths.live).unwrap(), before.files);
    assert_eq!(preserved_files(&paths.stage), after.files);
    assert!(read_intent(&folder).unwrap().is_none());
}

fn c10_setup(prefix: &str) -> (StagingDirectory, PathBuf, Instance, LauncherState) {
    let fixture = fixture_folder(prefix);
    let live = fixture
        .path()
        .join("game")
        .join("instances")
        .join("test");
    fs::create_dir_all(live.join("config")).unwrap();
    fs::create_dir_all(live.join("mods")).unwrap();
    fs::write(live.join("config/old.txt"), b"old config").unwrap();
    fs::write(live.join("mods/a.jar"), b"old jar").unwrap();
    let registered =
        backup_manifest("test", &live, collect_files(&live).unwrap()).instance;
    let state = fixture_state(fixture.path(), &registered);
    (fixture, live, registered, state)
}

#[test]
fn a_hidden_instance_with_an_unfinished_restore_can_be_shown_again() {
    let (_fixture, _live, registered, state) = c10_setup("hidden-restore");
    state.update(|data| {
        data.instances[0].kind = "version".into();
        data.instances[0].hidden = true;
        Ok(())
    }).unwrap();
    let folder = backup_folder(&state, &registered.id).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
    assert!(require_no_pending_restore(&state, &registered.id).is_err());
    assert!(!restore_instance_inner(&state, &registered.id).unwrap().hidden);
}

#[test]
fn c07_a_parked_restore_keeps_its_version_folder_reserved() {
    check_parked_name("Pack", "Pack");
}

#[cfg(windows)]
#[test]
fn follow_c07_parked_unicode_alias_is_reserved() {
    check_parked_name("Äther", "äther");
}

fn check_parked_name(name: &str, candidate: &str) {
    let root = fixture_folder("c07-reserved");
    let game = root.path().join("game");
    let live = game.join("versions").join(name);
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&live, token).unwrap();
    fs::create_dir_all(paths.previous.parent().unwrap()).unwrap();
    // The restore stopped after parking versions/Pack: the live path is vacant.
    let before = backup_manifest("test", &live, place(&paths.previous, b"parked files"));
    let mut registered = before.instance.clone();
    registered.kind = "version".into();
    registered.version_id = name.into();
    registered.game_folder = game.to_string_lossy().into_owned();
    let state = fixture_state(root.path(), &registered);
    let folder = backup_folder(&state, "test").unwrap();
    fs::create_dir_all(&folder).unwrap();
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: registered.clone(),
        after: registered.clone(),
        original: Some(identify_archive(Uuid::new_v4(), &before).unwrap()),
        selected: identify_archive(Uuid::new_v4(), &before).unwrap(),
    };
    write_intent(&folder, &intent).unwrap();
    assert!(!live.exists());
    assert_eq!(
        require_version_available(&state, &game, candidate).unwrap_err(),
        crate::errors::RESTORE_PENDING,
        "a new instance must not take the parked instance's path"
    );
    require_version_available(&state, &game, "Other").unwrap();

    // Both resource providers suggest a free name and validate the submitted one.
    let version = crate::resource_targets::VersionLite {
        dependencies: Vec::new(),
        id: "mod".into(), game_versions: vec!["1.21.1".into()], loaders: vec!["fabric".into()],
        version_type: "release".into(), date_published: String::new(),
    };
    let plan = crate::resource_targets::build_plan(
        "project", candidate, "mod", crate::resource_request::ResourceKind::Mod, &[], &[version],
        &[("1.21.1".into(), "release".into())],
    );
    let suggestion = crate::resource_targets::with_free_folder_name(&state, plan).suggestion.unwrap();
    let check = |name| crate::resource_targets::resource_create_folder(&state, name, "1.21.1").map_err(|error| error.code);
    assert_eq!(check(candidate).unwrap_err(), "instance.restorePending");
    assert_eq!(suggestion.name, format!("{candidate}-2"));
    assert_eq!(check(&suggestion.name).unwrap(), suggestion.name);

    // An intent nobody can read still reserves its registered instance.
    fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
    assert!(require_version_available(&state, &game, candidate).is_err());
    require_version_available(&state, &game, "Other").unwrap();
}

fn c10_change_stage(stage: &Path) -> Vec<FileRecord> {
    fs::write(stage.join("mods/a.jar"), b"changed jar").unwrap();
    fs::write(stage.join("mods/new.jar"), b"added mod").unwrap();
    fs::remove_file(stage.join("config/old.txt")).unwrap();
    collect_files(stage).unwrap()
}

/// The durable part of `commit_pack_update_using`: a changed stage, its
/// file list, and the pack-update intent, with the stage preserved.
fn c10_prepare_intent(
    state: &LauncherState,
    current: &Instance,
) -> (PackStage, RestoreIntent) {
    let mut after = current.clone();
    after.name = "pending pack update".into();
    c10_prepare_intent_with(state, current, after)
}

fn c10_prepare_intent_with(
    state: &LauncherState,
    current: &Instance,
    after: Instance,
) -> (PackStage, RestoreIntent) {
    let mut stage = stage_pack_update(state, current, 0).unwrap();
    let expected = c10_change_stage(stage.path());
    let folder = stage.folder.clone();
    let manifest_sha256 = write_pack_manifest(&folder, stage.token, &expected).unwrap();
    let intent = RestoreIntent {
        token: stage.token,
        kind: RestoreKind::PackUpdate,
        before: current.clone(),
        after,
        original: Some(RestoreIdentity {
            id: stage.original.id,
            manifest_sha256: stage.original.manifest_sha256.clone(),
        }),
        selected: RestoreIdentity {
            id: stage.token,
            manifest_sha256,
        },
    };
    save_intent(&mut stage.staging, state, &folder, &intent, &expected).unwrap();
    (stage, intent)
}

fn c10_pack_manifests(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("pack-update-"))
        .collect()
}

#[test]
fn startup_distinguishes_locked_clones_and_external_restores_from_user_directories() {
    let fixture = fixture_folder("managed-stages");
    let live = fixture.path().join("custom/registered");
    fs::create_dir_all(&live).unwrap();
    let registered = backup_manifest("registered", &live, vec![]).instance;
    let state = fixture_state(fixture.path(), &registered);
    let instances = instance_root(&state.snapshot().unwrap().config.game_directory).unwrap();
    let clone_path = || instances.join(format!(".clone-{}", Uuid::new_v4()));
    let external = || RestorePaths::new(&live, Uuid::new_v4()).unwrap().stage;
    let mut clone = StagingDirectory::create_locked(clone_path()).unwrap();
    let mut restore = StagingDirectory::create_locked(external()).unwrap();
    let abandoned = [clone.path().to_owned(), restore.path().to_owned()];
    let preserved = [clone_path(), external()];
    for dir in &preserved {
        fs::create_dir(dir).unwrap();
        make_directory_old(dir);
    }
    let mut complete = StagingDirectory::create_locked(clone_path()).unwrap();
    fs::write(complete.path().join(crate::pack_staging::KEPT_STAGE_MARKER), b"").unwrap();
    let kept = complete.path().to_owned();
    complete.preserve();
    drop(complete);
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(abandoned.iter().all(|dir| dir.is_dir()));
    clone.preserve();
    restore.preserve();
    drop((clone, restore));
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(abandoned.iter().all(|dir| !dir.exists()));
    assert!(preserved.iter().all(|dir| dir.is_dir()));
    assert!(kept.is_dir());
}

#[test]
fn recovery_copy_survives_startup_after_the_intent_is_cleared() {
    let (_fixture, _, registered, state) = c10_setup("kept-stage");
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &registered);
        drop(stage);
        let result = recover_restore_inner(&state, &registered.id).unwrap();
        let kept = PathBuf::from(result.preserved_directory.unwrap());
        fs::write(kept.join("extra"), b"user file").unwrap();
        make_directory_old(&kept);
        crate::pack_cleanup::cleanup_stale_pack_staging(&state);
        assert!(kept.join("mods/new.jar").is_file());
        assert_eq!(fs::read(kept.join("extra")).unwrap(), b"user file");
    });
}

#[test]
fn recovery_copy_stays_pending_when_marking_fails() {
    let (_fixture, _, registered, state) = c10_setup("kept-stage-failure");
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &registered);
        let path = stage.path().to_owned();
        let marker = path.join(crate::pack_staging::KEPT_STAGE_MARKER);
        fs::create_dir(&marker).unwrap();
        drop(stage);
        assert!(recover_restore_inner(&state, &registered.id).is_err());
        assert!(read_intent(&backup_folder(&state, &registered.id).unwrap()).unwrap().is_some());
        fs::remove_dir(marker).unwrap();
        crate::pack_cleanup::cleanup_stale_pack_staging(&state);
        assert!(path.join("mods/new.jar").is_file());
        recover_restore_inner(&state, &registered.id).unwrap();
    });
}

#[test]
fn startup_recovers_uncommitted_restore_stages_but_never_intent_copies() {
    let (fixture, live, registered, state) = c10_setup("restore-stages");
    let other = LauncherState::test_fixture(
        fixture.path().join("observer"),
        state.snapshot().unwrap(),
        crate::storage::test_client(),
    );
    let game = fixture.path().join("game");
    let version = game.join("versions/Pack");
    let paths = RestorePaths::new(&version, Uuid::new_v4()).unwrap();
    let mut unpacking = StagingDirectory::create_locked(paths.stage.clone()).unwrap();
    fs::create_dir(&paths.previous).unwrap();
    let runtime = runtime();
    let (state, managed) = blocking(&runtime, move || {
        let mut stage = stage_pack_update(&state, &registered, 0).unwrap();
        let managed = stage.path().to_owned();
        make_directory_old(&managed);
        crate::pack_cleanup::cleanup_stale_pack_staging(&state);
        assert!(managed.is_dir());
        stage.staging.preserve();
        drop(stage);
        (state, managed)
    });
    assert!(paths.stage.is_dir());
    unpacking.preserve();
    drop(unpacking);
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(!paths.stage.exists() && !managed.exists());
    assert!(paths.previous.is_dir() && live.is_dir());

    let (state, pending, intent) = blocking(&runtime, move || {
        let current = state.snapshot().unwrap().instances[0].clone();
        let (stage, intent) = c10_prepare_intent(&state, &current);
        let pending = stage.path().to_owned();
        drop(stage);
        (state, pending, intent)
    });
    make_directory_old(&pending);
    crate::pack_cleanup::cleanup_stale_pack_staging(&other);
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(pending.join("mods/new.jar").is_file());

    // A legacy owner wrote an intent before per-stage locks existed.
    fs::remove_file(pending.with_extension("lock")).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(pending.join("mods/new.jar").is_file());
    let folder = backup_folder(&state, &intent.before.id).unwrap();
    fs::write(folder.join(RESTORE_INTENT), b"broken").unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(pending.is_dir(), "an unreadable intent fails closed");
    clear_intent(&folder).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(!pending.exists());
}

fn published_update() -> (StagingDirectory, LauncherState, PackStage, RestoreIntent) {
    let root = fixture_folder("published-update");
    let game = root.path().join("game");
    let live = game.join("versions/Pack");
    fs::create_dir_all(live.join("config")).unwrap();
    fs::create_dir(live.join("mods")).unwrap();
    fs::write(live.join("mods/a.jar"), b"old jar").unwrap();
    fs::create_dir_all(live.join("saves/world")).unwrap();
    fs::write(live.join("saves/world/level.dat"), b"world").unwrap();
    fs::write(live.join("config/old.txt"), b"old config").unwrap();
    fs::write(live.join("Pack.json"), br#"{"id":"Pack"}"#).unwrap();
    let current = build_version_instance("Pack", "Pack", &live, &game.to_string_lossy(), "vanilla", "").unwrap();
    let state = fixture_state(root.path(), &current);
    blocking(&runtime(), move || {
        let (stage, intent) = c10_prepare_intent(&state, &current);
        swap_instance_directory_using(
            &state, &stage.folder, &intent, &stage.paths, &current, &intent.after,
            rename_owned_directory, replace_registered_instance,
        ).unwrap();
        (root, state, stage, intent)
    })
}

#[test]
fn startup_finishes_cleanup_after_the_update_intent_is_gone() {
    let (_root, state, mut stage, _) = published_update();
    let lock = stage.path().with_extension("lock");
    fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
    // A killed process releases the handle without running Drop.
    stage.staging.unlock();
    assert!(stage.paths.previous.is_dir() && lock.is_file());
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!stage.paths.previous.exists());
    assert!(!lock.exists());
    assert_eq!(fs::read(stage.paths.live.join("saves/world/level.dat")).unwrap(), b"world");
    assert!(Path::new(&stage.previous_backup.path).is_file());
}

#[test]
fn startup_cleanup_ignores_what_an_earlier_game_left_in_the_old_copy() {
    let (_root, state, mut stage, _) = published_update();
    fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
    stage.staging.unlock();
    // Launcher scratch is never part of a backup, and every started instance has some.
    for kind in ["run", "natives"] {
        let scratch = stage.paths.previous.join(format!(".launcher-temp/{kind}-{}", Uuid::new_v4()));
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("lwjgl.dll"), b"runtime").unwrap();
    }
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!stage.paths.previous.exists());
}

#[test]
fn startup_keeps_the_old_copy_once_the_new_one_was_written() {
    let (_root, state, mut stage, _) = published_update();
    fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
    stage.staging.unlock();
    // Same bytes, but written after the swap: only a full hash at every start could
    // tell, and this runs before the window shows the library.
    let world = stage.paths.live.join("saves/world/level.dat");
    fs::write(&world, fs::read(&world).unwrap()).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(stage.paths.previous.join("saves/world/level.dat").is_file());
}

#[test]
fn startup_removes_the_lock_if_only_the_lock_remains() {
    let (_root, state, mut stage, _) = published_update();
    let lock = stage.path().with_extension("lock");
    fs::remove_dir_all(&stage.paths.previous).unwrap();
    stage.staging.unlock();
    assert!(lock.is_file());
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!lock.exists());
    assert!(stage.paths.live.join("mods/new.jar").is_file());
}

#[test]
fn startup_keeps_restored_files_until_the_backup_can_replace_them() {
    let (_root, state, paths, intent, before, after) = backup_intent_after_crash("restore-lock", true);
    let folder = backup_folder(&state, &intent.before.id).unwrap();
    let lock = paths.stage.with_extension("lock");
    clear_intent(&folder).unwrap();
    let mut stage = StagingDirectory::create_locked(paths.stage.clone()).unwrap();
    save_intent(&mut stage, &state, &folder, &intent, &after.files).unwrap();
    fs::remove_dir(&paths.stage).unwrap();
    clear_intent(&folder).unwrap();
    stage.unlock();

    // This fixture's ZIP has the right manifest but no file data.
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(lock.is_file() && paths.previous.join("fixture").is_file());
    let archive = folder.join(format!("{}.zip", intent.original.unwrap().id));
    fs::remove_file(&archive).unwrap();
    write_archive_controlled(
        &paths.previous, &archive, &before.files, "launcher-backup.json",
        &serde_json::to_vec(&before).unwrap(), None,
    ).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(!paths.previous.exists() && !lock.exists());
    assert_eq!(collect_files(&paths.live).unwrap(), after.files);
}

#[test]
fn startup_leaves_an_uncertain_swap_alone() {
    let (root, state, mut stage, intent) = published_update();
    let paths = &stage.paths;
    let lock = paths.stage.with_extension("lock");
    let keep = || {
        crate::pack_cleanup::cleanup_stale_pack_staging(&state);
        assert!(lock.is_file());
        assert_eq!(fs::read(paths.previous.join("saves/world/level.dat")).unwrap(), b"world");
    };
    keep();
    stage.staging.unlock();
    let other = backup_folder(&state, "other").unwrap();
    fs::create_dir_all(&other).unwrap();
    write_intent(&other, &intent).unwrap();
    keep();
    fs::write(other.join(RESTORE_INTENT), b"broken").unwrap();
    keep();
    clear_intent(&other).unwrap();

    let owner = fs::read(&lock).unwrap();
    let mut foreign = owner.clone();
    foreign[0] ^= 1;
    for bytes in [&foreign[..], &stage_profile(&state)[..], b"", b"broken"] {
        fs::write(&lock, bytes).unwrap();
        keep();
    }
    fs::remove_file(&lock).unwrap();
    make_directory_old(&paths.previous);
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(paths.previous.is_dir());
    fs::write(&lock, owner).unwrap();

    let moved = root.path().join("moved");
    fs::rename(&paths.live, &moved).unwrap();
    keep();
    fs::rename(&moved, &paths.live).unwrap();
    let added = paths.live.join("mods/new.jar");
    let written = fs::metadata(&added).unwrap().modified().unwrap();
    fs::remove_file(&added).unwrap();
    keep();
    fs::write(&added, b"added mod").unwrap();
    // The same file as at the swap, not one written since.
    fs::File::options().write(true).open(&added).unwrap().set_modified(written).unwrap();
    let late = paths.previous.join("saves/late");
    fs::write(&late, b"only copy").unwrap();
    keep();
    fs::remove_file(late).unwrap();
    let marker = paths.previous.join(crate::pack_staging::KEPT_STAGE_MARKER);
    fs::write(&marker, b"").unwrap();
    keep();
    fs::remove_file(marker).unwrap();
    fs::create_dir(&paths.stage).unwrap();
    keep();
    let stamp = fs::read(&lock).unwrap();
    fs::write(&lock, stage_profile(&state)).unwrap();
    keep();
    fs::write(&lock, stamp).unwrap();
    assert!(paths.stage.is_dir());
    fs::remove_dir(&paths.stage).unwrap();

    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(!paths.previous.exists() && !lock.exists());
}

#[test]
fn startup_does_not_follow_links_or_guess_restore_names() {
    let (root, state, mut stage, _) = published_update();
    stage.staging.unlock();
    let paths = &stage.paths;
    let lock = paths.stage.with_extension("lock");
    let moved = root.path().join("moved");
    fs::rename(&paths.previous, &moved).unwrap();
    #[cfg(windows)]
    junction(&paths.previous, &moved);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &paths.previous).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert!(paths.previous.is_dir() && lock.is_file());
    assert!(moved.join("saves/world/level.dat").is_file());

    for token in ["mine".to_owned(), stage.token.simple().to_string(), Uuid::new_v4().to_string()] {
        let parent = lock.parent().unwrap();
        let fake = parent.join(format!(".restore-{token}.lock"));
        let previous = parent.join(format!(".before-restore-{token}"));
        fs::copy(&lock, &fake).unwrap();
        fs::create_dir(&previous).unwrap();
        crate::pack_cleanup::cleanup_stale_pack_staging(&state);
        assert!(fake.is_file() && previous.is_dir());
    }
}

#[test]
fn c10_a_pack_update_swaps_in_the_changed_copy_and_keeps_only_the_backup() {
    let (_fixture, live, registered, state) = c10_setup("c10-swap");
    let original = collect_files(&live).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    let (state, after, expected) = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            let expected = c10_change_stage(stage.path());
            let mut after = registered.clone();
            after.name = "updated pack title".into();
            let done =
                commit_pack_update(&state, stage, &registered, &after, &expected).unwrap();
            assert!(same_instance(&done.instance, &after).unwrap());
            (state, after, expected)
        })
        .await
        .unwrap()
    });
    assert_eq!(collect_files(&live).unwrap(), expected, "live inventory");
    assert!(
        same_instance(&state.snapshot().unwrap().instances[0], &after).unwrap(),
        "the updated registration is live"
    );
    let folder = backup_folder(&state, "test").unwrap();
    assert!(read_intent(&folder).unwrap().is_none(), "no intent");
    assert!(c10_pack_manifests(&folder).is_empty(), "no pack manifest");
    let mut archives = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("zip"))
        .collect::<Vec<_>>();
    archives.sort();
    assert_eq!(archives.len(), 1, "one automatic backup");
    assert_eq!(read_backup(&archives[0]).unwrap().files, original);
    let siblings = fs::read_dir(live.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        !siblings.iter().any(|name| {
            name.starts_with(".restore-") || name.starts_with(".before-restore-")
        }),
        "recovery staging directories are removed: {siblings:?}"
    );
}

#[test]
fn pack_copy_and_backup_keep_user_files_in_launcher_temp() {
    let (_fixture, live, registered, state) = c10_setup("user-temp");
    let scratch = live.join(".launcher-temp");
    let kept = [
        ".launcher-temp/config",
        ".launcher-temp/run-custom/item",
        ".launcher-temp/.stale-custom/item",
        ".launcher-temp/natives-custom/item",
    ];
    for path in kept {
        fs::create_dir_all(live.join(path).parent().unwrap()).unwrap();
        fs::write(live.join(path), b"user data").unwrap();
    }
    for prefix in ["run-", ".stale-", "natives-"] {
        let owned = scratch.join(format!("{prefix}{}", Uuid::new_v4()));
        fs::create_dir(&owned).unwrap();
        fs::write(owned.join("launcher.args"), b"runtime").unwrap();
    }
    blocking(&runtime(), move || {
        let stage = stage_pack_update(&state, &registered, 0).unwrap();
        let archive = read_backup(Path::new(&stage.previous_backup.path)).unwrap();
        for path in kept {
            assert!(archive.files.iter().any(|file| file.relative == path), "{path}");
            assert_eq!(fs::read(stage.path().join(path)).unwrap(), b"user data");
        }
        assert!(!stage.files.iter().any(|file| file.relative.ends_with("launcher.args")));
        assert!(matches_original_inventory(&live, &archive.files).unwrap());
        fs::write(scratch.join("extra"), b"new").unwrap();
        assert!(!matches_original_inventory(&live, &archive.files).unwrap());
        fs::remove_file(scratch.join("extra")).unwrap();
        let expected = c10_change_stage(stage.path());
        let done = commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
        for path in kept {
            assert_eq!(fs::read(live.join(path)).unwrap(), b"user data");
            fs::remove_file(live.join(path)).unwrap();
        }
        restore_inner(&state, &registered.id, &done.previous_backup.id).unwrap();
        for path in kept {
            assert_eq!(fs::read(live.join(path)).unwrap(), b"user data");
        }
    });
}

#[test]
fn c10_the_copy_leaves_out_runtime_scratch() {
    let (_fixture, live, registered, state) = c10_setup("c10-scratch");
    let scratch = live
        .join(".launcher-temp")
        .join(format!("run-{}", Uuid::new_v4()));
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            assert!(
                !stage.path().join(".launcher-temp").exists(),
                "a top-level scratch directory is not copied"
            );
            let live_inventory =
                collect_instance_files_controlled(&live, Some(&state)).unwrap();
            assert_eq!(stage.files, live_inventory);
            assert_eq!(stage.files.len(), 2);
            assert_eq!(collect_files(stage.path()).unwrap(), stage.files);
        })
        .await
        .unwrap()
    });
}

#[derive(Clone, Copy, Debug)]
enum PackFailure {
    ParkLive,
    PublishStage,
    Registry,
}

#[test]
fn c10_a_failure_at_each_step_of_the_swap_rolls_back_to_the_old_instance() {
    let cases = [
        (PackFailure::ParkLive, "park"),
        (PackFailure::PublishStage, "publish"),
        (PackFailure::Registry, "registry"),
    ];
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    for (failure, label) in cases {
        let (_fixture, live, registered, state) =
            c10_setup(&format!("c10-failure-{label}"));
        let original = collect_files(&live).unwrap();
        let expected_registration = registered.clone();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered, 0).unwrap();
                let stage_path = stage.path().to_owned();
                let expected = c10_change_stage(&stage_path);
                let mut after = registered.clone();
                after.name = "failed pack update".into();
                let error = match commit_pack_update_using(
                    &state,
                    stage,
                    &registered,
                    &after,
                    &expected,
                    |from, to| match failure {
                        PackFailure::ParkLive if from == live.as_path() => {
                            Err(std::io::Error::other("injected park failure"))
                        }
                        PackFailure::PublishStage if from == stage_path.as_path() => {
                            Err(std::io::Error::other("injected publish failure"))
                        }
                        _ => fs::rename(from, to),
                    },
                    |state, current, after| match failure {
                        PackFailure::Registry => Err("injected registry failure".into()),
                        _ => replace_registered_instance(state, current, after),
                    },
                ) {
                    Ok(_) => panic!("the injected swap failure is reported"),
                    Err(error) => error,
                };
                assert_eq!(error.code, "backup.restoreRolledBack", "{label}: {error:?}");
                assert_eq!(error.params.get("kind"), Some(&serde_json::json!("packUpdate")), "{label}: the record is a pack update");
                assert_eq!(
                    collect_files(&live).unwrap(),
                    original,
                    "{label}: the original live files are restored"
                );
                assert!(
                    same_instance(
                        &state.snapshot().unwrap().instances[0],
                        &expected_registration
                    )
                    .unwrap(),
                    "{label}: the original registration is kept"
                );
                let folder = backup_folder(&state, "test").unwrap();
                assert!(
                    read_intent(&folder).unwrap().is_none(),
                    "{label}: no intent remains"
                );
                assert!(
                    c10_pack_manifests(&folder).is_empty(),
                    "{label}: no manifest remains"
                );
                assert_eq!(
                    preserved_files(&stage_path),
                    expected,
                    "{label}: the changed copy is preserved"
                );
                // A later recovery entry point sees nothing to resume.
                assert!(read_intent(&folder).unwrap().is_none());
            })
            .await
            .unwrap()
        });
    }
}

#[test]
fn c10_an_interrupted_pack_update_is_recovered_from_its_intent_twice_safely() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    for layout in ["intentOnly", "liveParked", "stagePublished", "registrySwitched"] {
        let (_fixture, live, registered, state) =
            c10_setup(&format!("c10-interrupted-{layout}"));
        let original = collect_files(&live).unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let (stage, intent) = c10_prepare_intent(&state, &registered);
                let stage_path = stage.path().to_owned();
                let previous = stage.paths.previous.clone();
                let folder = stage.folder.clone();
                match layout {
                    "intentOnly" => {}
                    "liveParked" => fs::rename(&live, &previous).unwrap(),
                    "stagePublished" => {
                        fs::rename(&live, &previous).unwrap();
                        fs::rename(&stage_path, &live).unwrap();
                    }
                    "registrySwitched" => {
                        fs::rename(&live, &previous).unwrap();
                        fs::rename(&stage_path, &live).unwrap();
                        replace_registered_instance(&state, &registered, &intent.after).unwrap();
                    }
                    _ => unreachable!("unknown interrupted layout"),
                }
                let manifest = pack_manifest_path(&folder, intent.token).unwrap();
                let manifest_bytes = fs::read(&manifest).unwrap();
                let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                let recovered =
                    recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                        .unwrap_or_else(|error| panic!("{layout}: {error}"));
                assert!(same_instance(&recovered.instance, &registered).unwrap());
                assert!(
                    same_instance(&state.snapshot().unwrap().instances[0], &registered)
                        .unwrap(),
                    "{layout}: the original registration is restored"
                );
                assert_eq!(
                    collect_files(&live).unwrap(),
                    original,
                    "{layout}: the original files are live"
                );
                assert!(
                    read_intent(&folder).unwrap().is_none(),
                    "{layout}: no intent remains"
                );
                assert!(
                    c10_pack_manifests(&folder).is_empty(),
                    "{layout}: no manifest remains"
                );
                // Interrupted again before the intent was cleared: a second
                // recovery from the same intent leaves the same result.
                write_intent(&folder, &intent).unwrap();
                fs::write(&manifest, &manifest_bytes).unwrap();
                let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                    .unwrap_or_else(|error| panic!("{layout}, second pass: {error}"));
                assert_eq!(collect_files(&live).unwrap(), original, "{layout}: a second pass keeps the original");
                assert!(
                    same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap(),
                    "{layout}: a second pass keeps the original registration"
                );
                assert!(read_intent(&folder).unwrap().is_none(), "{layout}: no intent after the second pass");
                assert!(c10_pack_manifests(&folder).is_empty(), "{layout}: no manifest after the second pass");
            })
            .await
            .unwrap()
        });
    }
}

#[test]
fn c10_a_tampered_file_list_stops_recovery_and_moves_nothing() {
    let (_fixture, live, registered, state) = c10_setup("c10-tampered");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let (stage, intent) = c10_prepare_intent(&state, &registered);
            let folder = stage.folder.clone();
            let manifest = pack_manifest_path(&folder, intent.token).unwrap();
            let mut bytes = fs::read(&manifest).unwrap();
            bytes[0] ^= 0x01;
            fs::write(&manifest, bytes).unwrap();
            let live_before = collect_files(&live).unwrap();
            let stage_before = collect_files(stage.path()).unwrap();
            let current = instance(&state.snapshot().unwrap(), "test").unwrap();
            let error = match recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
            {
                Ok(_) => panic!("a changed file list must stop recovery"),
                Err(error) => error,
            };
            assert!(error.contains("更新文件清单已改变"), "{error}");
            assert_eq!(collect_files(&live).unwrap(), live_before);
            assert_eq!(collect_files(stage.path()).unwrap(), stage_before);
            assert!(
                same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap()
            );
            assert!(
                read_intent(&folder).unwrap().is_some(),
                "the intent is kept for a later retry"
            );
        })
        .await
        .unwrap()
    });
}

#[test]
fn c10_an_intent_written_before_pack_updates_reads_as_a_backup_restore() {
    let folder = fixture_folder("c10-legacy-intent");
    let live = folder.path().join("game/instances/test");
    let manifest = backup_manifest("test", &live, vec![]);
    let intent = RestoreIntent {
        token: Uuid::new_v4(),
        kind: RestoreKind::PackUpdate,
        before: manifest.instance.clone(),
        after: manifest.instance.clone(),
        original: Some(RestoreIdentity {
            id: Uuid::new_v4(),
            manifest_sha256: "original backup".into(),
        }),
        selected: RestoreIdentity {
            id: Uuid::new_v4(),
            manifest_sha256: "selected backup".into(),
        },
    };
    let mut value = serde_json::to_value(&intent).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("kind")
        .expect("the kind was serialized");
    fs::write(
        folder.path().join(RESTORE_INTENT),
        serde_json::to_vec(&value).unwrap(),
    )
    .unwrap();
    let read = read_intent(folder.path()).unwrap().unwrap();
    assert_eq!(read.kind, RestoreKind::Backup);
    assert_eq!(read.token, intent.token);
}

#[test]
fn c10_a_copy_that_differs_from_the_plan_is_not_committed() {
    let (_fixture, live, registered, state) = c10_setup("c10-mismatch");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .build()
        .unwrap();
    runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let original = collect_files(&live).unwrap();
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            let expected = c10_change_stage(stage.path());
            let incomplete = expected[..expected.len() - 1].to_vec();
            let mut after = registered.clone();
            after.name = "unplanned update".into();
            let error =
                match commit_pack_update(&state, stage, &registered, &after, &incomplete) {
                    Ok(_) => panic!("a copy that differs from the plan is refused"),
                    Err(error) => error,
                };
            assert!(
                error
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("更新副本与计划不一致")),
                "{error:?}"
            );
            assert_eq!(collect_files(&live).unwrap(), original);
            assert!(
                same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap()
            );
            let folder = backup_folder(&state, "test").unwrap();
            assert!(read_intent(&folder).unwrap().is_none());
            assert!(c10_pack_manifests(&folder).is_empty());
        })
        .await
        .unwrap()
    });
}

#[test]
fn c10_a_change_made_during_the_swap_keeps_the_old_directory() {
    let (_fixture, live, registered, state) = c10_setup("c10-late");
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let (done, expected) = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            let expected = c10_change_stage(stage.path());
            let parked = live.clone();
            let done = commit_pack_update_using(
                &state,
                stage,
                &registered,
                &registered,
                &expected,
                |from, to| {
                    // Written by something else after the last check.
                    if from == parked.as_path() {
                        fs::write(parked.join("config/late.txt"), b"written during the update")?;
                    }
                    fs::rename(from, to)
                },
                replace_registered_instance,
            )
            .unwrap();
            (done, expected)
        })
        .await
        .unwrap()
    });
    let kept = PathBuf::from(done.previous_directory.expect("the old directory is kept"));
    assert_eq!(fs::read(kept.join("config/late.txt")).unwrap(), b"written during the update");
    assert_eq!(collect_files(&_fixture.path().join("game/instances/test")).unwrap(), expected);
}

#[test]
fn c10_a_change_made_before_the_swap_stops_the_update() {
    let (_fixture, live, registered, state) = c10_setup("c10-before-swap");
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            let stage_path = stage.path().to_owned();
            let expected = c10_change_stage(&stage_path);
            // Written by something else while the update ran.
            fs::write(live.join("config/late.txt"), b"written during the update").unwrap();
            let changed = collect_files(&live).unwrap();
            let mut after = registered.clone();
            after.name = "refused pack update".into();
            let error = match commit_pack_update(&state, stage, &registered, &after, &expected) {
                Ok(_) => panic!("a live directory that changed is not swapped"),
                Err(error) => error,
            };
            assert_eq!(error.code, "modpack.planChanged", "{error:?}");
            assert_eq!(collect_files(&live).unwrap(), changed, "the live directory is as the user left it");
            assert!(same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap());
            let folder = backup_folder(&state, "test").unwrap();
            assert!(read_intent(&folder).unwrap().is_none(), "no intent");
            assert!(c10_pack_manifests(&folder).is_empty(), "no file list");
            assert!(!stage_path.exists(), "the copy is removed");
        })
        .await
        .unwrap()
    });
}

#[test]
fn c10_a_change_made_during_the_backup_stops_the_update() {
    let (_fixture, live, registered, state) = c10_setup("c10-during-backup");
    let changed = live.clone();
    crate::test_points::hook(&live, "backup", move || {
        fs::write(changed.join("config/old.txt"), b"edited while the backup was written").unwrap();
    });
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let error = match stage_pack_update(&state, &registered, 0) {
                Ok(_) => panic!("a copy that differs from the backup is not made"),
                Err(error) => error,
            };
            assert_eq!(error.code, "modpack.planChanged", "{error:?}");
            assert_eq!(fs::read(live.join("config/old.txt")).unwrap(), b"edited while the backup was written");
            let siblings: Vec<_> = fs::read_dir(live.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(siblings, ["test"], "no copy is left");
        })
        .await
        .unwrap()
    });
}

#[test]
fn c10_a_name_written_in_another_case_inside_an_existing_folder_is_committed() {
    let (_fixture, live, registered, state) = c10_setup("c10-case");
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let expected = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            // The new version spells the folder `Config`; the copy's folder is `config`.
            fs::write(stage.path().join("Config/new.toml"), b"new setting").unwrap();
            let mut expected = stage.files.clone();
            expected.push(FileRecord {
                relative: "Config/new.toml".into(),
                size: b"new setting".len() as u64,
                sha256: format!("{:x}", Sha256::digest(b"new setting")),
            });
            expected.sort_by(|a, b| a.relative.cmp(&b.relative));
            commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
            expected
        })
        .await
        .unwrap()
    });
    assert_eq!(fs::read(live.join("config/new.toml")).unwrap(), b"new setting");
    assert_eq!(collect_files(&live).unwrap().len(), expected.len());
}

#[test]
fn c10_a_file_list_left_by_an_earlier_update_is_cleared() {
    let (_fixture, _live, registered, state) = c10_setup("c10-sweep");
    let folder = backup_folder(&state, "test").unwrap();
    fs::create_dir_all(&folder).unwrap();
    let stale = folder.join(format!("pack-update-{}.json", Uuid::new_v4()));
    let partial = folder.join(format!(".pack-update-{}.part", Uuid::new_v4()));
    let other = folder.join("pack-update-notes.json");
    for path in [&stale, &partial, &other] {
        fs::write(path, b"[]").unwrap();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let done = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&state, &registered, 0).unwrap();
            let expected = collect_files(stage.path()).unwrap();
            commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap()
        })
        .await
        .unwrap()
    });
    assert!(done.previous_directory.is_none(), "an unchanged old directory is removed");
    assert!(!stale.exists() && !partial.exists(), "the leftovers of an earlier update are gone");
    assert!(other.exists(), "a file that is not one of them stays");
}

#[test]
fn a_file_that_goes_while_its_folder_is_listed_is_not_part_of_it() {
    let (_fixture, live, _, _) = c10_setup("listed-away");
    let before = collect_files(&live).unwrap();
    // An antivirus program drops a copy beside a changed file and takes it away again.
    let copy = live.join("mods/A.JAR.tmp");
    fs::write(&copy, b"copy").unwrap();
    let gone = copy.clone();
    crate::test_points::hook(&copy, "entry", move || fs::remove_file(gone).unwrap());
    let listed = collect_files(&live).unwrap();
    assert!(!copy.exists(), "the copy went during the listing");
    assert_eq!(listed, before);
}

#[test]
fn c10_an_old_folder_the_process_could_not_finish_removing_goes_at_the_next_start() {
    let (_fixture, live, registered, state) = c10_setup("c10-cleanup");
    let state = std::sync::Arc::new(state);
    let others = {
        let parent = live.parent().unwrap().to_owned();
        move || {
            fs::read_dir(&parent)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name != "test")
                .collect::<Vec<_>>()
        }
    };
    // The update is complete and its record is gone; only the old folder is left to remove.
    crate::test_points::hook(&live, "cleanup", || panic!("the process ends here"));
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let updating = state.clone();
    let ended = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || {
            let stage = stage_pack_update(&updating, &registered, 0).unwrap();
            let expected = c10_change_stage(stage.path());
            commit_pack_update(&updating, stage, &registered, &registered, &expected).map(|_| ())
        })
        .await
    });
    assert!(ended.is_err(), "the update was cut off while it cleaned up");
    require_no_pending_restore(&state, "test").unwrap();
    assert!(!others().is_empty(), "the old folder is still there");
    crate::pack_cleanup::cleanup_stale_pack_staging(&state);
    assert_eq!(others(), Vec::<String>::new());
    assert_eq!(fs::read(live.join("mods/a.jar")).unwrap(), b"changed jar");
}

/// A change written to the registration after the crash and before the
/// recovery: a rename and a launch time, plus play time when given.
fn edit_after_crash(state: &LauncherState, played: u64) {
    state
        .update(|data| {
            let value = &mut data.instances[0];
            value.name = "renamed after the crash".into();
            value.last_played = Some("2026-11-22T08:00:00Z".into());
            value.total_play_time += played;
            Ok(())
        })
        .unwrap();
}

fn version_of(value: &Instance) -> [&str; 3] {
    [&value.version_id, &value.loader, &value.loader_version]
}

/// A restore of an archive from another version, interrupted after the
/// archive's files were published. `switched` says whether the archived
/// registration was written before the crash.
fn backup_intent_after_crash(
    prefix: &str,
    switched: bool,
) -> (StagingDirectory, LauncherState, RestorePaths, RestoreIntent, BackupManifest, BackupManifest) {
    let root = fixture_folder(prefix);
    let live = root.path().join("game").join("instances").join("test");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&live, token).unwrap();
    let mut before = backup_manifest("test", &live, place(&paths.previous, b"original files"));
    before.instance.name = "title before the restore".into();
    before.instance.notes = "notes before the restore".into();
    before.instance.total_play_time = 600;
    before.instance.last_played = Some("2026-11-01T10:00:00Z".into());
    let mut after = backup_manifest("test", &live, place(&paths.live, b"selected restored files"));
    after.instance.name = "archived title".into();
    after.instance.notes = "archived notes".into();
    after.instance.version_id = "1.19.2".into();
    after.instance.loader = "forge".into();
    after.instance.loader_version = "43.3.0".into();
    after.instance.total_play_time = 120;
    after.instance.last_played = Some("2026-10-01T10:00:00Z".into());
    let registered = if switched { &after.instance } else { &before.instance };
    let state = fixture_state(root.path(), registered);
    let folder = backup_folder(&state, "test").unwrap();
    fs::create_dir_all(&folder).unwrap();
    let (original, selected) = (Uuid::new_v4(), Uuid::new_v4());
    write_backup_manifest(&folder, original, &before);
    write_backup_manifest(&folder, selected, &after);
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: before.instance.clone(),
        after: after.instance.clone(),
        original: Some(identify_archive(original, &before).unwrap()),
        selected: identify_archive(selected, &after).unwrap(),
    };
    write_intent(&folder, &intent).unwrap();
    (root, state, paths, intent, before, after)
}

#[test]
fn interrupted_instances_list_survives_bad_intents_and_a_busy_operation() {
    let (_root, state, _paths, mut intent, _, _) = backup_intent_after_crash("list-swaps", false);
    let _busy = state.operation.try_lock().unwrap();
    let folder = |id| {
        let path = backup_folder(&state, id).unwrap();
        fs::create_dir_all(&path).unwrap();
        path
    };
    fs::write(folder("broken").join(RESTORE_INTENT), b"unfinished").unwrap();
    write_intent(&folder("wrong-owner"), &intent).unwrap();
    intent.kind = RestoreKind::PackUpdate;
    intent.before.id = "gone".into();
    intent.after.id = "gone".into();
    intent.before.name = "Old title".into();
    write_intent(&folder("gone"), &intent).unwrap();
    for (hidden, marked) in [(false, false), (true, false), (false, true)] {
        state.update(|data| {
            data.instances[0].name = "Renamed".into();
            data.instances[0].hidden = hidden;
            data.instances[0].folder_missing_since = marked.then(String::new);
            Ok(())
        }).unwrap();
        let mut rows = interrupted_instances(&state).unwrap();
        rows.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        assert_eq!(serde_json::to_value(rows).unwrap(), json!([
            {"instanceId":"gone", "name":"Old title", "kind":"packUpdate", "missing":true},
            {"instanceId":"test", "name":"Renamed", "kind":"backup", "missing":(hidden || marked)}
        ]));
    }
    assert_eq!(fs::read(folder("broken").join(RESTORE_INTENT)).unwrap(), b"unfinished");
}

#[cfg(windows)]
#[test]
fn case_rename_keeps_a_published_update_recoverable() {
    let (holder, old, mut record, state) = c10_setup("renamed-version");
    let game = holder.path().join("game");
    let live = game.join("versions/Pack");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    fs::rename(old, &live).unwrap();
    fs::write(live.join("Pack.json"), br#"{"id":"Pack"}"#).unwrap();
    record.version_id = "Pack".into();
    record.kind = "version".into();
    record.isolated = true;
    record.loader = "vanilla".into();
    record.game_folder = game.display().to_string();
    record.game_directory = live.display().to_string();
    state.update(|data| {
        data.instances[0] = record.clone();
        Ok(())
    }).unwrap();
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &record);
        fs::rename(&live, &stage.paths.previous).unwrap();
        fs::rename(stage.path(), &live).unwrap();
        drop(stage);
        fs::rename(&live, live.with_file_name("pack")).unwrap();
        sync_version_instances(&state).unwrap();
        assert_eq!(interrupted_instances(&state).unwrap().len(), 1);
        recover_restore_inner(&state, &record.id).unwrap();
        assert!(interrupted_instances(&state).unwrap().is_empty());
    });
}

#[test]
fn pending_pack_update_survives_expiry_and_recovers_a_parked_folder() {
    let (_root, old, mut record, state) = c10_setup("parked-version");
    let game = _root.path().join("game");
    let live = game.join("versions").join(&record.version_id);
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    fs::rename(old, &live).unwrap();
    fs::write(live.join("1.20.1.json"), br#"{"id":"1.20.1"}"#).unwrap();
    record.kind = "version".into();
    record.isolated = true;
    record.loader = "vanilla".into();
    record.game_folder = game.display().to_string();
    record.game_directory = live.display().to_string();
    state.update(|data| {
        data.instances[0] = record.clone();
        Ok(())
    }).unwrap();
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &record);
        fs::rename(&live, &stage.paths.previous).unwrap();
        assert!(interrupted_instances(&state).unwrap().is_empty(), "the update is still at work");
        drop(stage);
        state.update(|data| {
            let old = chrono::Utc::now() - chrono::Duration::days(31);
            data.instances[0].folder_missing_since = Some(old.to_rfc3339());
            Ok(())
        }).unwrap();
        sync_version_instances(&state).unwrap();
        assert!(instance(&state.snapshot().unwrap(), &record.id).is_ok(), "pending record expired");
        assert!(interrupted_instances(&state).unwrap()[0].missing);
        recover_restore_inner(&state, &record.id).unwrap();
        assert_eq!(fs::read(live.join("mods/a.jar")).unwrap(), b"old jar");
        assert!(interrupted_instances(&state).unwrap().is_empty());
        sync_version_instances(&state).unwrap();
        assert_eq!(visible_instances(&state.snapshot().unwrap())[0].id, record.id);
    });
}

#[test]
fn expired_registration_recovers_only_from_the_matching_backup() {
    let (_root, state, paths, mut intent, before, _) = backup_intent_after_crash("expired-restore", false);
    fs::rename(&paths.live, &paths.stage).unwrap();
    state.update(|data| {
        data.instances.clear();
        Ok(())
    }).unwrap();
    let folder = backup_folder(&state, "test").unwrap();
    clear_intent(&folder).unwrap();
    intent.before.notes = "changed since backup".into();
    write_intent(&folder, &intent).unwrap();
    assert!(recover_restore_inner(&state, "test").is_err());
    assert!(state.snapshot().unwrap().instances.is_empty());
    assert!(!paths.live.exists());
    clear_intent(&folder).unwrap();
    intent.before = before.instance.clone();
    write_intent(&folder, &intent).unwrap();
    recover_restore_inner(&state, "test").unwrap();
    assert_eq!(collect_files(&paths.live).unwrap(), before.files);
    assert!(same_instance(&state.snapshot().unwrap().instances[0], &before.instance).unwrap());
    assert!(interrupted_instances(&state).unwrap().is_empty());
}

#[test]
fn a_rename_and_launch_time_after_a_crash_survive_backup_recovery() {
    for switched in [false, true] {
        let label = if switched { "registry switched" } else { "registry not switched" };
        let (_root, state, paths, intent, before, after) =
            backup_intent_after_crash("rename-after-crash-backup", switched);
        edit_after_crash(&state, 0);
        let folder = backup_folder(&state, "test").unwrap();
        let current = instance(&state.snapshot().unwrap(), "test").unwrap();
        let paths = intent_paths(&intent, &current, &paths.live).unwrap();
        let recovered = recover_with_state(&state, &folder, &intent, &paths, Some(&current))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        let registered = state.snapshot().unwrap().instances[0].clone();
        assert!(same_instance(&recovered.instance, &registered).unwrap(), "{label}");
        assert_eq!(registered.name, "renamed after the crash", "{label}: the rename stays");
        assert_eq!(
            registered.last_played.as_deref(),
            Some("2026-11-22T08:00:00Z"),
            "{label}: the launch time stays"
        );
        // What the restore wrote and nobody changed since is undone.
        assert_eq!(version_of(&registered), version_of(&before.instance), "{label}");
        assert_eq!(registered.notes, before.instance.notes, "{label}");
        assert_eq!(registered.total_play_time, before.instance.total_play_time, "{label}");
        assert_eq!(collect_files(&paths.live).unwrap(), before.files, "{label}: original files live");
        assert_eq!(preserved_files(&paths.stage), after.files, "{label}: restored copy kept");
        assert!(read_intent(&folder).unwrap().is_none(), "{label}: no intent remains");
        assert!(pack_update_target(&state, &registered).is_ok(), "{label}: nothing refuses any more");
    }
}

#[test]
fn a_rename_and_launch_time_after_a_crash_survive_pack_update_recovery() {
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    for layout in ["intentOnly", "registrySwitched"] {
        let (_fixture, live, registered, state) =
            c10_setup(&format!("rename-after-crash-pack-{layout}"));
        let original = collect_files(&live).unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                // A pack update writes only what its files depend on.
                let mut after = registered.clone();
                after.version_id = "1.20.4".into();
                after.loader = "fabric".into();
                after.loader_version = "0.16.9".into();
                let (stage, intent) = c10_prepare_intent_with(&state, &registered, after);
                let folder = stage.folder.clone();
                if layout == "registrySwitched" {
                    fs::rename(&live, &stage.paths.previous).unwrap();
                    fs::rename(stage.path(), &live).unwrap();
                    replace_registered_instance(&state, &registered, &intent.after).unwrap();
                }
                edit_after_crash(&state, 90);
                let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                let recovered =
                    recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                        .unwrap_or_else(|error| panic!("{layout}: {error}"));
                let now = state.snapshot().unwrap().instances[0].clone();
                assert!(same_instance(&recovered.instance, &now).unwrap(), "{layout}");
                assert_eq!(now.name, "renamed after the crash", "{layout}: the rename stays");
                assert_eq!(now.last_played.as_deref(), Some("2026-11-22T08:00:00Z"), "{layout}");
                assert_eq!(now.total_play_time, registered.total_play_time + 90, "{layout}: play time stays");
                assert_eq!(version_of(&now), version_of(&registered), "{layout}: the old version is back");
                assert_eq!(collect_files(&live).unwrap(), original, "{layout}: original files live");
                assert!(read_intent(&folder).unwrap().is_none(), "{layout}: no intent remains");
                assert!(c10_pack_manifests(&folder).is_empty(), "{layout}: no manifest remains");
                assert!(pack_update_target(&state, &now).is_ok(), "{layout}: a new update is allowed");
            })
            .await
            .unwrap()
        });
    }
}

#[test]
fn recovery_still_refuses_a_registration_for_other_files() {
    let (_root, state, paths, intent, _before, _after) =
        backup_intent_after_crash("other-files-after-crash", true);
    state
        .update(|data| {
            data.instances[0].version_id = "1.21.1".into();
            Ok(())
        })
        .unwrap();
    let folder = backup_folder(&state, "test").unwrap();
    let current = instance(&state.snapshot().unwrap(), "test").unwrap();
    let live_files = collect_files(&paths.live).unwrap();
    let error = recover_with_state(&state, &folder, &intent, &paths, Some(&current))
        .err()
        .expect("a version that neither side of the swap has is refused");
    assert!(error.contains("实例已改变"), "{error}");
    assert_eq!(collect_files(&paths.live).unwrap(), live_files, "nothing moved");
    assert!(read_intent(&folder).unwrap().is_some(), "the intent is kept");
}

#[test]
fn a_pending_restore_refuses_launch_and_edits_but_not_its_recovery() {
    let (_fixture, _live, registered, state) = c10_setup("pending-refusal");
    require_no_pending_restore(&state, "test").expect("nothing is pending yet");
    let folder = backup_folder(&state, "test").unwrap();
    fs::create_dir_all(&folder).unwrap();
    let intent = RestoreIntent {
        token: Uuid::new_v4(),
        kind: RestoreKind::PackUpdate,
        before: registered.clone(),
        after: registered.clone(),
        original: None,
        selected: RestoreIdentity { id: Uuid::new_v4(), manifest_sha256: "pending".into() },
    };
    write_intent(&folder, &intent).unwrap();
    let code = |error: String| crate::errors::expected(error).code;
    assert_eq!(code(require_no_pending_restore(&state, "test").unwrap_err()), "instance.restorePending");
    // Every resource writer (install, update, rollback, toggle) checks here.
    let content =
        crate::resource_deletion::require_resource_stopped(&state, &registered.version_id, Some("test")).unwrap_err();
    assert_eq!(content.code, "instance.restorePending", "content changes");
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let launch = runtime.block_on(async {
        let task = state.control.reserve_launch(&registered.version_id, Some("test".into())).unwrap();
        crate::game_launch::with_launch_preparation(&state, &task, &registered.version_id, Some("test"), |_| async {
            Err::<(), _>("the launch was prepared".to_owned())
        })
        .await
        .unwrap_err()
    });
    assert_eq!(code(launch), "instance.restorePending", "launch");
    assert!(
        same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap(),
        "no launch time was written"
    );
    // Recovery, and the report that it is needed, are not blocked by it.
    assert!(restore_target(&state, &registered).is_ok(), "recovery can still run");
    assert_eq!(pack_update_target(&state, &registered).unwrap_err().code, "backup.restoreRecoveryRequired");
    // An unreadable record still counts as pending.
    fs::write(folder.join(RESTORE_INTENT), b"not a restore record").unwrap();
    assert_eq!(code(require_no_pending_restore(&state, "test").unwrap_err()), "instance.restorePending");

    // Edits made through a window run the same check after taking the
    // lock and before they write. A loader switch runs it in its plan.
    let pending = "require_no_pending_restore(";
    for (source, function, lock, guard, write) in [
        (concat!(
            include_str!("../instances.rs"),
            include_str!("../instance_loader.rs"),
            include_str!("../assistant/tools.rs"),
        ), "pub async fn update_instance(", "let _operation = state.operation.lock().await;", pending, "save_instance_changes("),
        (include_str!("../instance_loader.rs"), "pub async fn change_instance_loader(", "let _operation = state", "plan_loader_switch(", "switch_instance_loader("),
        (include_str!("../assistant/tools.rs"), "pub(crate) async fn change_instance_loader_for_state(", "let _operation = state", "plan_loader_switch(", "switch_instance_loader("),
        (include_str!("../instance_loader.rs"), "pub(crate) fn plan_loader_switch(", "normalize_target_loader(", pending, "Ok(LoaderSwitchPlan {"),
        (include_str!("../instance_isolation.rs"), "pub(crate) fn set_instance_isolation_inner(", "let _guard = state", pending, "state.update(|data| {"),
        (concat!(
            include_str!("../local_import.rs"),
            include_str!("../world_transfer.rs"),
        ), "pub async fn import_world(", "let _guard = state.operation.lock().await;", "stopped_game_root(", "tokio::task::spawn_blocking"),
        (concat!(
            include_str!("../local_import.rs"),
            include_str!("../world_transfer.rs"),
        ), "pub async fn import_local_resources(", "let _guard = state.operation.lock().await;", "stopped_game_root(", "tokio::task::spawn_blocking"),
        (include_str!("../resource_updates.rs"), "fn recover_resource_update_inner(", "let data = state.snapshot()?;", pending, "resource_transactions::recover_one("),
    ] {
        let (_, body) = source.split_once(function).unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let body = crate::storage::executable_source(body);
        let lock = body.find(lock).expect(function);
        let guard = lock + body[lock..].find(guard).expect(function);
        let write = body.find(write).expect(function);
        assert!(guard < write, "{function}");
    }
}

#[test]
fn u5_change_instance_loader_resolves_base_version_and_preserves_instance_data() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/instance-tests")
        .join(format!("loader-switch-{}", Uuid::new_v4()));
    let game_dir = root.join("game");
    let inst_dir = game_dir.join("instances/survival");
    fs::create_dir_all(game_dir.join("versions/1.21.1")).unwrap();
    fs::create_dir_all(game_dir.join("versions/fabric-loader-0.16.9-1.21.1")).unwrap();
    fs::create_dir_all(inst_dir.join("saves/world")).unwrap();
    fs::write(inst_dir.join("saves/world/level.dat"), b"world").unwrap();
    fs::write(
        game_dir.join("versions/1.21.1/1.21.1.json"),
        r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#,
    )
    .unwrap();
    fs::write(
        game_dir.join("versions/fabric-loader-0.16.9-1.21.1/fabric-loader-0.16.9-1.21.1.json"),
        r#"{"id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1","launcherMetadata":{"loader":"fabric"},"libraries":[]}"#,
    )
    .unwrap();
    let mut persisted = Persisted::default();
    persisted.config.game_directory = game_dir.to_string_lossy().into_owned();
    let state = LauncherState::test_fixture(root.join("data"), persisted, crate::storage::test_client());
    let mut initial = build_instance("Survival", "fabric-loader-0.16.9-1.21.1", &inst_dir, "fabric", "0.16.9").unwrap();
    initial.notes = "Keep my notes".into();
    initial.max_memory_mb = Some(4096);
    let registered = register(&state, initial).unwrap();

    assert_eq!(resolve_instance_game_version(&state, &registered).unwrap(), "1.21.1");

    let (switched, _) = apply_instance_loader_update(
        &state,
        &registered.id,
        "1.21.1-forge-52.0.10",
        "forge",
        "52.0.10",
        &crate::loader_parents::LoaderParents::default(),
    )
    .unwrap();
    assert_eq!(switched.version_id, "1.21.1-forge-52.0.10");
    assert_eq!(switched.loader, "forge");
    assert_eq!(switched.loader_version, "52.0.10");
    assert_eq!(switched.notes, "Keep my notes");
    assert_eq!(switched.max_memory_mb, Some(4096));
    assert_eq!(switched.game_directory, registered.game_directory);
    assert!(inst_dir.join("saves/world/level.dat").is_file());

    let (vanilla, _) = apply_instance_loader_update(&state, &registered.id, "1.21.1", "vanilla", "", &crate::loader_parents::LoaderParents::default()).unwrap();
    assert_eq!(vanilla.version_id, "1.21.1");
    assert_eq!(vanilla.loader, "vanilla");
    assert_eq!(vanilla.loader_version, "");
    assert_eq!(resolve_instance_game_version(&state, &vanilla).unwrap(), "1.21.1");

    assert!(apply_instance_loader_update(&state, &registered.id, "1.21.1", "unknown", "1.0", &crate::loader_parents::LoaderParents::default()).is_err());

    drop(state);
    fs::remove_dir_all(&root).unwrap();
}

fn named_pack_fixture() -> (StagingDirectory, LauncherState, Instance) {
    let holder = fixture_folder("named-pack");
    let root = holder.path().join("game");
    let directory = root.join("versions/Pack");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"1.21.1"}"#).unwrap();
    let pack = build_version_instance("Pack", "Pack", &directory, &root.to_string_lossy(), "vanilla", "").unwrap();
    let state = fixture_state(holder.path(), &pack);
    (holder, state, pack)
}

#[test]
fn bookmark_writes_resolve_the_instance_before_checking_restore() {
    let (_holder, state, pack) = named_pack_fixture();
    let runtime = runtime();
    let save = |id| runtime.block_on(crate::servers::save_server_for_state(
        &state, "Pack", id, "Test".into(), "test.example.invalid".into(), false,
    ));
    let file = Path::new(&pack.game_directory).join("servers.dat");
    let folder = backup_folder(&state, &pack.id).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(RESTORE_INTENT), b"pending").unwrap();
    for id in [None, Some(pack.id.as_str())] {
        assert_eq!(save(id).unwrap_err(), crate::errors::RESTORE_PENDING);
    }
    assert!(!file.exists());
}

#[test]
fn bookmark_writes_resolve_the_running_game_by_directory_or_instance() {
    let (_holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_directory);
    for (directory, id) in [(root, "another"), (root.parent().unwrap(), pack.id.as_str())] {
        state.games.fixture_running_directory(directory, Some(id));
        let error = runtime().block_on(crate::servers::save_server_for_state(
            &state, "Pack", None, "Test".into(), "test.example.invalid".into(), false,
        )).unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "instance.running");
        assert!(!root.join("servers.dat").exists());
    }
}

#[test]
fn version_only_content_writes_refuse_a_pending_restore() {
    let (_holder, state, pack) = named_pack_fixture();
    let state = Arc::new(state);
    let folder = backup_folder(&state, &pack.id).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(RESTORE_INTENT), b"pending").unwrap();
    runtime().block_on(async {
        let result = crate::datapacks::toggle_world_datapack_for_state(
            &state, "Pack".into(), None, "World".into(), "pack.zip".into(),
        ).await;
        assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
        // Looking at the worlds changes nothing.
        assert!(crate::content::list_worlds_for_state(&state, "Pack".into(), None).await.is_ok());
    });
}

#[test]
fn a_loader_switch_refuses_a_pack_in_an_inactive_game_folder() {
    let (holder, state, pack) = named_pack_fixture();
    let other = holder.path().join("other");
    fs::create_dir_all(other.join("versions/Pack")).unwrap();
    fs::write(other.join("versions/Pack/Pack.json"), br#"{"id":"Pack","inheritsFrom":"1.20.1"}"#).unwrap();
    fs::create_dir_all(other.join("versions/1.20.1")).unwrap();
    fs::write(other.join("versions/1.20.1/1.20.1.json"), br#"{"id":"1.20.1"}"#).unwrap();
    state.update(|data| {
        data.config.normalize_game_folders();
        data.config.game_directory = other.display().to_string();
        data.config.normalize_game_folders();
        Ok(())
    }).unwrap();

    match plan_loader_switch(&state, &pack.id, "vanilla", None) {
        Ok(plan) => panic!("planned an install of {} in the wrong folder", plan.game_version),
        Err(error) => {
            assert_eq!(error.code, "download.retryOtherFolder");
            assert_eq!(error.params["path"], pack.game_folder);
        }
    }
    assert!(backup_files(&state, &pack.id).is_empty());
}

#[test]
fn restoring_vanilla_clears_omitted_fields_and_releases_the_loader_parent() {
    let (_holder, state, pack) = named_pack_fixture();
    blocking(&runtime(), move || {
        let vanilla = backup_inner(&state, &pack).unwrap();
        state.update(|data| {
            let named = &mut data.instances[0];
            named.loader = "fabric".into();
            named.loader_version = "0.16".into();
            named.derived_from = Some("installer".into());
            named.issue = Some("loaderDamaged".into());
            data.instances.push(Instance {
                id: "parent".into(), version_id: "installer".into(), kind: "version".into(),
                game_folder: pack.game_folder.clone(), hidden: true, ..Default::default()
            });
            Ok(())
        }).unwrap();

        let restored = restore_inner(&state, &pack.id, &vanilla.id).unwrap();
        let saved = current(&state, &pack.id);
        assert_eq!(saved.derived_from, None);
        assert_eq!(saved.issue, None);
        assert!(!current(&state, "parent").hidden);

        let previous = restored.previous_backup.unwrap();
        restore_inner(&state, &pack.id, &previous.id).unwrap();
        assert_eq!(current(&state, &pack.id).derived_from.as_deref(), Some("installer"));
        assert!(current(&state, "parent").hidden);
    });
}

#[test]
fn pack_update_recovery_returns_the_hidden_parent_to_the_original_loader() {
    let (_holder, state, mut pack) = named_pack_fixture();
    blocking(&runtime(), move || {
        pack.derived_from = Some("old".into());
        state.update(|data| {
            data.instances[0] = pack.clone();
            for name in ["old", "new"] {
                data.instances.push(Instance {
                    id: name.into(), version_id: name.into(), kind: "version".into(),
                    game_folder: pack.game_folder.clone(), hidden: name == "old", ..Default::default()
                });
            }
            Ok(())
        }).unwrap();
        let mut after = pack.clone();
        after.derived_from = Some("new".into());
        after.loader_version = "0.16".into();
        let stage = stage_pack_update(&state, &pack, 0).unwrap();
        fs::write(stage.path().join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"new"}"#).unwrap();
        let expected = collect_files(stage.path()).unwrap();
        let error = commit_pack_update_using(
            &state, stage, &pack, &after, &expected, rename_owned_directory,
            |state, _, after| {
                state.update(|data| {
                    data.instances[0] = after.clone();
                    data.instances[1].hidden = false;
                    data.instances[2].hidden = true;
                    Ok(())
                })?;
                Err("interrupted after registration".into())
            },
        ).err().unwrap();
        assert_eq!(error.code, "backup.restoreRolledBack");
        assert_eq!(current(&state, &pack.id).derived_from, pack.derived_from);
        assert!(current(&state, "old").hidden);
        assert!(!current(&state, "new").hidden);
    });
}

#[test]
fn a_loader_switch_never_rewrites_a_shared_version_profile() {
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(format!("shared-profile-{}", Uuid::new_v4())),
    )
    .unwrap();
    let root = holder.path().join("game");
    let fabric = json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    });
    for (id, metadata) in [
        ("1.21.1", json!({
            "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main",
            "libraries": [], "arguments": { "game": ["--username", "${auth_player_name}"] }
        })),
        ("fabric-loader-0.16.9-1.21.1", fabric.clone()),
        // Another launcher's folder named like an official version.
        ("1.20.1", json!({ "id": "1.20.1", "inheritsFrom": "1.21.1" })),
        ("Survival", json!({ "id": "Survival", "inheritsFrom": "1.21.1" })),
        ("Survival-Child", json!({ "id": "Survival-Child", "inheritsFrom": "Survival" })),
        ("Lonely", json!({ "id": "Lonely", "inheritsFrom": "1.21.1" })),
    ] {
        let directory = root.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();
    }
    fs::write(root.join("versions/1.21.1/1.21.1.jar"), b"client jar").unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        download_source: "official".into(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted {
            config,
            instances: vec![Instance {
                // A legacy managed instance that launches through the loader folder.
                id: "legacy".into(),
                name: "Legacy".into(),
                version_id: "fabric-loader-0.16.9-1.21.1".into(),
                game_directory: root.join("instances/legacy").to_string_lossy().into_owned(),
                kind: "managed".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    ));
    fs::write(
        state.data_dir.join("version-manifest-mojang.json"),
        serde_json::to_vec(&json!({
            "latest": { "release": "1.21.1", "snapshot": "1.21.1" },
            "versions": [
                { "id": "1.21.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/a/1.21.1.json", "sha1": "a".repeat(40) },
                { "id": "1.20.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/b/1.20.1.json", "sha1": "b".repeat(40) }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    // The scan gives every folder its own isolated version instance.
    sync_version_instances(&state).unwrap();
    state
        .update(|data| {
            for record in data.instances.iter_mut().filter(|record| record.is_version_folder()) {
                record.isolated = true;
                record.game_directory = root.join("versions").join(&record.version_id).to_string_lossy().into_owned();
            }
            Ok(())
        })
        .unwrap();
    let id_of = |version: &str| {
        state
            .snapshot()
            .unwrap()
            .instances
            .into_iter()
            .find(|record| record.is_version_folder() && record.version_id == version)
            .unwrap()
            .id
    };
    let profiles = || {
        ["1.21.1", "fabric-loader-0.16.9-1.21.1", "1.20.1", "Survival"]
            .map(|id| fs::read(root.join(format!("versions/{id}/{id}.json"))).unwrap())
    };
    let before = profiles();
    let records = state.snapshot().unwrap().instances;

    // The official profile, an official name, a loader folder a managed
    // instance launches through and a folder another profile inherits from
    // are all refused before any backup or install.
    for version in ["1.21.1", "1.20.1", "fabric-loader-0.16.9-1.21.1", "Survival"] {
        let error = plan_loader_switch(&state, &id_of(version), "forge", None).err().unwrap();
        assert_eq!(error.code, "instance.loaderSwitchShared", "{version}");
    }
    // The rewrite refuses as well; an OptiFine import reaches it only after
    // its install.
    let rewrite = apply_instance_loader_update(
        &state,
        &id_of("1.21.1"),
        "fabric-loader-0.16.9-1.21.1",
        "fabric",
        "0.16.9",
        &crate::loader_parents::LoaderParents::default(),
    )
    .unwrap_err();
    assert_eq!(crate::errors::expected(rewrite).code, "instance.loaderSwitchShared");
    assert_eq!(profiles(), before, "no shared profile was rewritten");
    let snapshot = state.snapshot().unwrap();
    assert!(!snapshot
        .owned_profiles
        .contains_key(&owned_profile_key(&root.join("versions/1.21.1/1.21.1.json"))));
    assert_eq!(serde_json::to_value(&snapshot.instances).unwrap(), serde_json::to_value(&records).unwrap());
    assert!(backup_files(&state, &id_of("1.21.1")).is_empty(), "no backup was taken");

    // An instance's own profile still switches.
    assert!(plan_loader_switch(&state, &id_of("Lonely"), "forge", None).is_ok());
    let (switched, _) = apply_instance_loader_update(
        &state,
        &id_of("Lonely"),
        "fabric-loader-0.16.9-1.21.1",
        "fabric",
        "0.16.9",
        &crate::loader_parents::LoaderParents::default(),
    )
    .unwrap();
    assert_eq!(switched.loader, "fabric");
    let lonely: Value =
        serde_json::from_slice(&fs::read(root.join("versions/Lonely/Lonely.json")).unwrap()).unwrap();
    assert_eq!(lonely["inheritsFrom"], "1.21.1");
    assert_eq!(lonely["mainClass"], fabric["mainClass"]);
}

#[test]
fn a_loader_switch_hides_the_loader_folder_it_created_and_releases_the_old_one() {
    const FABRIC: &str = "fabric-loader-0.16.9-1.21.1";
    const FORGE: &str = "1.21.1-forge-52.0.10";
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(format!("switch-parent-{}", Uuid::new_v4())),
    )
    .unwrap();
    let root = holder.path().join("game");
    let write = |id: &str, metadata: Value| {
        let directory = root.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    };
    write("1.21.1", json!({ "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main" }));
    write(FABRIC, json!({
        "id": FABRIC, "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    }));
    write("Survival", json!({ "id": "Survival", "inheritsFrom": "1.21.1" }));
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let game_folder = config.game_directory.clone();
    // Survival was created with Fabric, which hid the loader folder.
    let survival = Instance {
        loader: "fabric".into(),
        loader_version: "0.16.9".into(),
        derived_from: Some(FABRIC.into()),
        ..build_version_instance("Survival", "Survival", &root.join("versions/Survival"), &game_folder, "fabric", "0.16.9").unwrap()
    };
    let state = Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, instances: vec![survival.clone()], ..Default::default() },
        crate::storage::test_client(),
    ));
    let visible = || {
        sync_version_instances(&state).unwrap();
        let mut versions: Vec<String> =
            visible_instances(&state.snapshot().unwrap()).into_iter().map(|record| record.version_id).collect();
        versions.sort();
        versions
    };
    assert_eq!(visible(), ["1.21.1", "Survival"]);
    let runtime = runtime();
    let switch = |loader: &'static str, version: &'static str, installed: &'static str| {
        let current = instance(&state.snapshot().unwrap(), &survival.id).unwrap();
        let install_root = root.clone();
        runtime
            .block_on(run_loader_switch(&state, &current, LoaderSwitchBackup::SkippedByUser, loader, version, async move {
                // The install creates its loader folder only when missing.
                let directory = install_root.join("versions").join(installed);
                if !directory.exists() {
                    fs::create_dir_all(&directory).unwrap();
                    fs::write(
                        directory.join(format!("{installed}.json")),
                        json!({ "id": installed, "inheritsFrom": "1.21.1", "mainClass": "net.minecraftforge.bootstrap.ForgeBootstrap" }).to_string(),
                    )
                    .unwrap();
                }
                Ok::<_, String>((installed.to_owned(), loader.to_owned(), version.to_owned()))
            }))
            .unwrap()
            .instance
    };

    // Switching to Forge installs its folder: it is hidden behind
    // Survival, and the Fabric folder Survival no longer uses is shown.
    let forge = switch("forge", "52.0.10", FORGE);
    assert_eq!(forge.derived_from.as_deref(), Some(FORGE));
    assert_eq!(visible(), ["1.21.1", "Survival", FABRIC]);
    // Reinstalling the same Forge keeps that link.
    let again = switch("forge", "52.0.10", FORGE);
    assert_eq!(again.derived_from.as_deref(), Some(FORGE));
    assert_eq!(visible(), ["1.21.1", "Survival", FABRIC]);
    // Back to the Fabric folder that is already there: nothing new is
    // hidden and the Forge folder is shown again.
    let fabric = switch("fabric", "0.16.9", FABRIC);
    assert_eq!(fabric.derived_from, None);
    assert_eq!(visible(), ["1.21.1", FORGE, "Survival", FABRIC]);
}

/// A registered Fabric 1.21.1 instance with a world and a mod, in a state
/// whose game directory and data directory both live in the fixture.
fn loader_switch_fixture(prefix: &str) -> (StagingDirectory, Arc<LauncherState>, Instance) {
    let root = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(format!("{prefix}-{}", Uuid::new_v4())),
    )
    .unwrap();
    let game_dir = root.path().join("game");
    let inst_dir = game_dir.join("instances/survival");
    fs::create_dir_all(game_dir.join("versions/1.21.1")).unwrap();
    fs::create_dir_all(game_dir.join("versions/fabric-loader-0.16.9-1.21.1")).unwrap();
    fs::write(
        game_dir.join("versions/1.21.1/1.21.1.json"),
        r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#,
    )
    .unwrap();
    fs::write(
        game_dir.join("versions/fabric-loader-0.16.9-1.21.1/fabric-loader-0.16.9-1.21.1.json"),
        r#"{"id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1","launcherMetadata":{"loader":"fabric"},"libraries":[]}"#,
    )
    .unwrap();
    fs::create_dir_all(inst_dir.join("saves/world")).unwrap();
    fs::create_dir_all(inst_dir.join("mods")).unwrap();
    fs::write(inst_dir.join("saves/world/level.dat"), b"world").unwrap();
    fs::write(inst_dir.join("mods/create.jar"), b"mod").unwrap();
    let state = Arc::new(LauncherState::test_fixture(
        root.path().join("data"),
        Persisted {
            config: crate::models::Config {
                game_directory: game_dir.to_string_lossy().into_owned(),
                download_source: "official".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    ));
    let registered = register(
        &state,
        build_instance(
            "Survival",
            "fabric-loader-0.16.9-1.21.1",
            &inst_dir,
            "fabric",
            "0.16.9",
        )
        .unwrap(),
    )
    .unwrap();
    (root, state, registered)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn forge_install() -> Result<(String, String, String), String> {
    Ok(("1.21.1-forge-52.0.10".into(), "forge".into(), "52.0.10".into()))
}

/// The install the fixture's instance starts with.
fn fabric_install() -> Result<(String, String, String), String> {
    Ok(("fabric-loader-0.16.9-1.21.1".into(), "fabric".into(), "0.16.9".into()))
}

/// An install that changes the loader of `before`, Fabric and Forge in turn.
fn other_install(before: &Instance) -> Result<(String, String, String), String> {
    if before.loader == "forge" {
        fabric_install()
    } else {
        forge_install()
    }
}

/// An automatic pre-switch backup of `value` dated `created_at`, as one
/// written while the clock read that time. Returns its file name.
fn dated_switch_backup(state: &LauncherState, value: &Instance, created_at: &str) -> String {
    let id = Uuid::new_v4().to_string();
    let folder = backup_folder(state, &value.id).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let manifest = serde_json::to_vec(&BackupManifest {
        format_version: 1,
        instance: value.clone(),
        created_at: created_at.into(),
        files: Vec::new(),
        dependencies: BTreeMap::new(),
        loader_switch: true,
    })
    .unwrap();
    let name = format!("{id}.zip");
    let mut zip = ZipWriter::new(fs::File::create(folder.join(&name)).unwrap());
    zip.start_file("launcher-backup.json", backup_file_options(manifest.len() as u64))
        .unwrap();
    zip.write_all(&manifest).unwrap();
    zip.finish().unwrap();
    name
}

fn current(state: &LauncherState, id: &str) -> Instance {
    instance(&state.snapshot().unwrap(), id).unwrap()
}

/// Every file in the instance's backup folder, sorted.
fn backup_files(state: &LauncherState, instance_id: &str) -> Vec<String> {
    let folder = backup_folder(state, instance_id).unwrap();
    let mut names = fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                // Antivirus scanners back a freshly written backup up as an
                // upper-case `.tmp` copy; it is not a launcher backup.
                .filter(|name| !crate::parts::scanner_copy(name))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Leaves the fixture's world as another session would, so that no earlier
/// backup holds the same files.
fn played(root: &StagingDirectory, session: u8) {
    fs::write(root.path().join("game/instances/survival/saves/world/level.dat"), [session; 5]).unwrap();
}

fn blocking<T: Send + 'static>(
    runtime: &tokio::runtime::Runtime,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    runtime.block_on(async { tokio::task::spawn_blocking(work).await.unwrap() })
}

#[test]
fn failed_loader_commit_restores_the_profile_and_ownership() {
    let (_holder, root, _, state) = conversion_fixture("switch", "1.21.1");
    let state = Arc::new(state);
    let worker = state.clone();
    let runtime = runtime();
    let registered = blocking(&runtime, move || {
        convert_managed_instance_inner(&worker, "switch", Some("Survival")).unwrap()
    });
    let path = root.join("versions/Survival/Survival.json");
    let original = br#"{ "id":"Survival","inheritsFrom":"1.21.1","custom":true }"#;
    fs::write(&path, original).unwrap();
    remember_owned_profile(&state, &path, original).unwrap();
    let before = state.snapshot().unwrap().owned_profiles;
    let backup = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
    fs::write(state.data_dir.join("state.json"), b"changed").unwrap();
    let result = runtime.block_on(record_loader_change(&state, &registered, Some(backup),
        &crate::loader_parents::LoaderParents::default(), Ok(("1.21.1".into(), "vanilla".into(), String::new()))));
    assert!(result.is_err());
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(state.snapshot().unwrap().owned_profiles, before);
}

#[test]
fn backup_counts_the_manifest_in_entry_and_expansion_limits() {
    let fixture = fixture_folder("archive-limits");
    let output = fixture.path().join("backup.zip");
    let mut record = FileRecord { relative: "data".into(), size: 0, sha256: String::new() };
    let write = |files: &[FileRecord]| {
        write_archive_controlled(fixture.path(), &output, files, "launcher-backup.json", b"{}", None)
    };
    assert_eq!(write(&vec![record.clone(); 100_000]).unwrap_err(), "ZIP 文件数量超过限制");
    assert_eq!(write(&[record.clone()]).unwrap_err(), BACKUP_CHANGED, "the file went before it was read");
    record.size = 32 * 1024 * 1024 * 1024;
    assert_eq!(write(&[record]).unwrap_err(), "ZIP 解压大小超过限制");
    assert!(!output.exists());
}

#[test]
fn failed_loader_rollback_keeps_the_backup_and_the_external_edit() {
    let (_holder, root, _, state) = conversion_fixture("switch", "1.21.1");
    let state = Arc::new(state);
    let worker = state.clone();
    let runtime = runtime();
    let registered = blocking(&runtime, move || {
        convert_managed_instance_inner(&worker, "switch", Some("Survival")).unwrap()
    });
    let backup = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
    let saved = backup.path.clone();
    let failed = crate::instance_profiles::rewrite_version_folder_profile_with(
        &state, &registered, "1.21.1", "vanilla", |_, _, _| Ok(()), |path, _| {
            fs::write(path, b"external edit").unwrap();
            Err("state write failed".to_owned())
        },
    );
    let error = runtime.block_on(record_loader_change(&state, &registered, Some(backup),
        &crate::loader_parents::LoaderParents::default(), failed)).unwrap_err();
    assert!(error.contains(&saved));
    assert!(Path::new(&saved).is_file());
    assert_eq!(fs::read(root.join("versions/Survival/Survival.json")).unwrap(), b"external edit");
}

#[test]
fn unreadable_backup_manifest_is_not_published() {
    let (_fixture, _live, mut registered, state) = c10_setup("manifest-limit");
    registered.name = "x".repeat(16 * 1024 * 1024);
    blocking(&runtime(), move || {
        let result = backup_inner(&state, &registered);
        assert_eq!(result.unwrap_err(), "备份清单过大");
        let folder = backup_folder(&state, &registered.id).unwrap();
        assert_eq!(crate::parts::file_count(folder), 0);
    });
}

#[test]
fn portable_export_requires_dependencies_but_automatic_backup_still_works() {
    let (root, state, instance) = loader_switch_fixture("missing-parent");
    fs::remove_file(root.path().join("game/versions/1.21.1/1.21.1.json")).unwrap();
    let output = root.path().join("Pack.zip");
    let runtime = runtime();
    let backup = runtime.block_on(backup_before_loader_change(&state, &instance)).unwrap();
    assert!(read_backup(Path::new(&backup.path)).unwrap().loader_switch);
    let path = output.to_string_lossy().into_owned();
    let error = runtime.block_on(async move {
        tokio::task::spawn_blocking(move || export_zip_inner(&state, &instance.id, &path))
            .await.unwrap().unwrap_err()
    });
    assert!(error.contains("依赖"), "{error}");
    assert_eq!(crate::errors::expected(error).code, "instance.exportDependenciesUnknown");
    assert!(!output.exists());
}

#[test]
fn u7_loader_switch_backup_records_the_old_loader_before_the_metadata_changes() {
    let (_root, state, registered) = loader_switch_fixture("loader-switch-backup");
    let runtime = runtime();
    let backup = runtime
        .block_on(backup_before_loader_change(&state, &registered))
        .unwrap();
    // The backup is complete while the registration still names the old
    // loader: nothing has been installed or recorded yet.
    assert_eq!(current(&state, &registered.id).version_id, "fabric-loader-0.16.9-1.21.1");
    let manifest = read_backup(Path::new(&backup.path)).unwrap();
    assert!(manifest.loader_switch, "marked as an automatic pre-switch backup");
    assert!(backup.loader_switch);
    assert!(backup_entry(Path::new(&backup.path), &backup.id, backup.size, &manifest).loader_switch);
    assert_eq!(manifest.instance.version_id, "fabric-loader-0.16.9-1.21.1");
    assert_eq!(manifest.instance.loader, "fabric");
    for file in ["saves/world/level.dat", "mods/create.jar"] {
        assert!(manifest.files.iter().any(|record| record.relative == file), "{file}");
    }

    let change = runtime
        .block_on(record_loader_change(&state, &registered, Some(backup.clone()), &crate::loader_parents::LoaderParents::default(), forge_install()))
        .unwrap();
    assert_eq!(change.instance.version_id, "1.21.1-forge-52.0.10");
    assert_eq!(change.instance.loader, "forge");
    assert_eq!(change.backup_id.as_deref(), Some(backup.id.as_str()));
    assert!(Path::new(&backup.path).is_file(), "a recorded switch keeps its backup");
    assert_eq!(current(&state, &registered.id).version_id, "1.21.1-forge-52.0.10");

    // Other backups are not marked, so pruning never counts them.
    let (state2, value) = (state.clone(), current(&state, &registered.id));
    let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
    assert!(!read_backup(Path::new(&manual.path)).unwrap().loader_switch);
}

#[test]
fn u7_a_switch_that_does_not_happen_removes_its_unused_backup() {
    let (_root, state, registered) = loader_switch_fixture("loader-switch-failed-install");
    let runtime = runtime();
    let backup = runtime
        .block_on(backup_before_loader_change(&state, &registered))
        .unwrap();
    // Kaspersky's System Watcher can leave an upper-case `.tmp` copy of the
    // freshly written archive next to it. The folder check must not read
    // that copy as a second launcher backup.
    let folder = backup_folder(&state, &registered.id).unwrap();
    fs::write(folder.join(format!("{}.tmp", backup.id.to_uppercase())), b"scanner copy").unwrap();
    let error = runtime
        .block_on(record_loader_change(
            &state,
            &registered,
            Some(backup.clone()),
            &crate::loader_parents::LoaderParents::default(),
            Err("加载器安装失败".into()),
        ))
        .unwrap_err();
    assert_eq!(error, "加载器安装失败");
    let unchanged = current(&state, &registered.id);
    assert_eq!(unchanged.version_id, "fabric-loader-0.16.9-1.21.1");
    assert_eq!(unchanged.loader, "fabric");
    assert_eq!(unchanged.loader_version, "0.16.9");
    assert!(!Path::new(&backup.path).exists(), "the instance is as the backup recorded it");
    assert!(backup_files(&state, &registered.id).is_empty());

    // A switch without a backup (same loader, or skipped by the user) is
    // recorded with no backup id.
    let change = runtime
        .block_on(record_loader_change(&state, &registered, None, &crate::loader_parents::LoaderParents::default(), forge_install()))
        .unwrap();
    assert_eq!(change.backup_id, None);
    assert_eq!(change.instance.loader, "forge");
}

#[cfg(windows)]
#[test]
fn aurora_discarding_a_backup_retries_a_transient_scanner_handle() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_root, state, registered) = loader_switch_fixture("loader-switch-discard-retry");
    let runtime = runtime();
    let backup = runtime
        .block_on(backup_before_loader_change(&state, &registered))
        .unwrap();
    // Deny delete until Windows has actually rejected the first attempt.
    // A sleeping worker could release too early or outlive every retry.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1)
        .open(&backup.path)
        .unwrap();
    crate::storage::with_transient_lock(held, || discard_backup(&state, &backup)).unwrap();
    assert!(!Path::new(&backup.path).exists());
    assert!(backup_files(&state, &registered.id).is_empty());
}

#[test]
fn a_loader_switch_reuses_an_intact_backup_of_the_same_files() {
    let (root, state, registered) = loader_switch_fixture("loader-switch-reuse");
    let runtime = runtime();
    let (state2, value) = (state.clone(), registered.clone());
    let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
    let zip = |backup: &InstanceBackup| format!("{}.zip", backup.id);

    // A switch that turns out to change nothing must not take the player's own backup with it.
    let change = runtime
        .block_on(run_loader_switch(&state, &registered, LoaderSwitchBackup::Required, "fabric", "latest", async { fabric_install() }))
        .unwrap();
    assert_eq!(change.backup_id, None);
    assert_eq!(backup_files(&state, &registered.id), [zip(&manual)]);

    // The drive needs no room for a second copy.
    let (state2, value) = (state.clone(), registered.clone());
    let same = blocking(&runtime, move || loader_switch_backup(&state2, &value, &|_| Some(0))).unwrap();
    assert_eq!(same.id, manual.id);

    // One changed byte anywhere needs a backup of its own.
    let world = root.path().join("game/instances/survival/saves/world/level.dat");
    fs::write(&world, b"World").unwrap();
    let changed = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
    assert_ne!(changed.id, manual.id);
    fs::write(&world, b"world").unwrap();

    // So does a changed registration, which a restore would bring back.
    let mut renamed = registered.clone();
    renamed.loader_version = "0.16.8".into();
    let other = runtime.block_on(backup_before_loader_change(&state, &renamed)).unwrap();
    assert!(![&manual.id, &changed.id].contains(&&other.id));

    // And a damaged archive, whose list of files still reads well.
    let mut bytes = fs::read(&manual.path).unwrap();
    let name = b"saves/world/level.dat";
    let at = bytes.windows(name.len()).position(|part| part == name).unwrap() + name.len();
    bytes[at] ^= 0xff;
    fs::write(&manual.path, bytes).unwrap();
    assert!(read_backup(Path::new(&manual.path)).is_ok());
    let fresh = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
    assert_ne!(fresh.id, manual.id);

    let change = runtime
        .block_on(run_loader_switch(&state, &registered, LoaderSwitchBackup::Required, "forge", "52.0.10", async { forge_install() }))
        .unwrap();
    assert_eq!(change.backup_id, Some(fresh.id));
}

#[test]
fn a_reused_backup_is_one_a_restore_would_take() {
    let (root, state, registered) = loader_switch_fixture("loader-switch-reuse-checks");
    let runtime = runtime();
    let (state2, value) = (state.clone(), registered.clone());
    let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();

    // The instance changed while the archive was being checked.
    let source = root.path().join("game/instances/survival");
    let folder = Path::new(&manual.path).parent().unwrap().to_path_buf();
    let files = collect_instance_files_controlled(&source, None).unwrap();
    let reusable = || {
        let (state, value, folder, source, files) =
            (state.clone(), registered.clone(), folder.clone(), source.clone(), files.clone());
        blocking(&runtime, move || {
            let dependencies = crate::instance_dependencies::instance_dependencies(&state, &value).unwrap_or_default();
            reusable_backup(&state, &value, &folder, &source, &files, &dependencies)
        })
    };
    played(&root, 1);
    assert_eq!(reusable().unwrap_err(), BACKUP_CHANGED);
    fs::write(source.join("saves/world/level.dat"), b"world").unwrap();
    assert_eq!(reusable().unwrap().unwrap().id, manual.id);

    // A file the list does not name makes a restore refuse the archive.
    let archive = fs::OpenOptions::new().read(true).write(true).open(&manual.path).unwrap();
    let mut zip = ZipWriter::new_append(archive).unwrap();
    zip.start_file("extra.txt", backup_file_options(5)).unwrap();
    zip.write_all(b"extra").unwrap();
    zip.finish().unwrap();
    let fresh = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
    assert_ne!(fresh.id, manual.id);
}

/// A power cut can leave a file full of zeros. It must not stand in the way of a backup.
#[test]
fn a_backup_takes_files_that_compress_to_almost_nothing() {
    let (root, state, registered) = loader_switch_fixture("backup-blank-files");
    let runtime = runtime();
    let source = root.path().join("game/instances/survival");
    let blank = vec![0u8; 5 * 1024 * 1024];
    let repeated = b"voxel ".repeat(500_000);
    fs::create_dir_all(source.join("small")).unwrap();
    fs::write(source.join("blank.dat"), &blank).unwrap();
    fs::write(source.join("repeated.log"), &repeated).unwrap();
    // Each of these is below the size that is looked at alone; together they are not.
    for index in 0..12 {
        fs::write(source.join(format!("small/{index}.dat")), &blank[..1024 * 1024]).unwrap();
    }
    let (state2, value) = (state.clone(), registered.clone());
    let backup = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();

    for name in ["blank.dat", "repeated.log", "small/3.dat"] {
        fs::remove_file(source.join(name)).unwrap();
    }
    let (state2, id, backup_id) = (state.clone(), registered.id.clone(), backup.id.clone());
    blocking(&runtime, move || restore_inner(&state2, &id, &backup_id)).unwrap();
    assert_eq!(fs::read(source.join("blank.dat")).unwrap(), blank);
    assert_eq!(fs::read(source.join("repeated.log")).unwrap(), repeated);
    assert_eq!(fs::read(source.join("small/3.dat")).unwrap(), &blank[..1024 * 1024]);
}

#[test]
fn u7_only_the_newest_two_loader_switch_backups_are_kept() {
    let (root, state, registered) = loader_switch_fixture("loader-switch-prune");
    let runtime = runtime();
    let (state2, value) = (state.clone(), registered.clone());
    let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
    let mut switches = Vec::new();
    for round in 0..3 {
        played(&root, round);
        let before = current(&state, &registered.id);
        let backup = runtime
            .block_on(backup_before_loader_change(&state, &before))
            .unwrap();
        switches.push(format!("{}.zip", backup.id));
        let change = runtime
            .block_on(record_loader_change(&state, &before, Some(backup), &crate::loader_parents::LoaderParents::default(), other_install(&before)))
            .unwrap();
        assert_ne!(change.instance.loader, before.loader, "each switch changes the loader");
    }
    let mut expected = vec![
        format!("{}.zip", manual.id),
        switches[1].clone(),
        switches[2].clone(),
    ];
    expected.sort();
    assert_eq!(
        backup_files(&state, &registered.id),
        expected,
        "the oldest pre-switch backup is removed, the manual backup is kept"
    );

    // Nothing is pruned while a restore record exists: it names backups.
    let folder = backup_folder(&state, &registered.id).unwrap();
    fs::write(folder.join(RESTORE_INTENT), b"not a restore record").unwrap();
    played(&root, 3);
    let before = current(&state, &registered.id);
    let backup = runtime
        .block_on(backup_before_loader_change(&state, &before))
        .unwrap();
    runtime
        .block_on(record_loader_change(&state, &before, Some(backup), &crate::loader_parents::LoaderParents::default(), other_install(&before)))
        .unwrap();
    let zips = backup_files(&state, &registered.id)
        .into_iter()
        .filter(|name| name.ends_with(".zip"))
        .count();
    assert_eq!(zips, 4);
    fs::remove_file(folder.join(RESTORE_INTENT)).unwrap();
}

#[test]
fn u7_a_switch_that_changes_nothing_keeps_every_earlier_backup() {
    let (root, state, registered) = loader_switch_fixture("loader-switch-no-op");
    let runtime = runtime();
    // Two real switches, Fabric to Forge and back, leave two restore points.
    let mut kept = Vec::new();
    for round in 0..2 {
        played(&root, round);
        let before = current(&state, &registered.id);
        let target = if before.loader == "forge" { "fabric" } else { "forge" };
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &before,
                LoaderSwitchBackup::Required,
                target,
                "",
                async { other_install(&before) },
            ))
            .unwrap();
        let backup_id = change.backup_id.expect("a real switch names its backup");
        kept.push(format!("{backup_id}.zip"));
    }
    kept.sort();
    let fabric = current(&state, &registered.id);
    assert_eq!(installed_loader(&fabric), ("fabric-loader-0.16.9-1.21.1", "fabric".into(), "0.16.9"));
    assert_eq!(backup_files(&state, &registered.id), kept);

    // Asking for the newest Fabric without a version, or for "latest", as
    // the assistant and MCP may, backs up first, since it may resolve to
    // another build. Here it resolves to the build the instance has.
    played(&root, 2);
    for requested in ["", "latest"] {
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &fabric,
                LoaderSwitchBackup::Required,
                "fabric",
                requested,
                async {
                    assert_eq!(backup_files(&state, &registered.id).len(), 3, "backed up first");
                    fabric_install()
                },
            ))
            .unwrap();
        assert_eq!(change.backup_id, None, "{requested:?}: no backup is reported");
        assert_eq!(installed_loader(&change.instance), installed_loader(&fabric));
        assert_eq!(
            backup_files(&state, &registered.id),
            kept,
            "{requested:?}: its backup is removed and no earlier one is pruned"
        );
    }
}

#[test]
fn u7_pruning_keeps_the_backup_the_switch_just_took() {
    let (_root, state, registered) = loader_switch_fixture("loader-switch-clock");
    let runtime = runtime();
    // Two pre-switch backups written while the clock was ahead, so the one
    // this switch takes is dated before both.
    let _older = dated_switch_backup(&state, &registered, "2999-01-01T00:00:00+00:00");
    let newer = dated_switch_backup(&state, &registered, "2999-01-02T00:00:00+00:00");
    let change = runtime
        .block_on(run_loader_switch(
            &state,
            &registered,
            LoaderSwitchBackup::Required,
            "forge",
            "52.0.10",
            async { forge_install() },
        ))
        .unwrap();
    let taken = format!("{}.zip", change.backup_id.expect("the switch names its backup"));
    let folder = backup_folder(&state, &registered.id).unwrap();
    let manifest = read_backup(&folder.join(&taken)).expect("the reported backup exists");
    assert_eq!(installed_loader(&manifest.instance), installed_loader(&registered));
    let mut expected = vec![taken, newer];
    expected.sort();
    assert_eq!(
        backup_files(&state, &registered.id),
        expected,
        "the new backup and the newest other one are kept"
    );

    // Nothing is pruned for a backup that is not among them.
    dated_switch_backup(&state, &registered, "2999-01-03T00:00:00+00:00");
    let unknown = Uuid::new_v4().to_string();
    assert_eq!(prune_loader_switch_backups(&state, &registered.id, &unknown), Ok(0));
    assert_eq!(backup_files(&state, &registered.id).len(), 3);
}

#[test]
fn u7_a_refused_pre_switch_backup_names_its_reason_and_keeps_nothing() {
    let (root, state, registered) = loader_switch_fixture("loader-switch-refused");
    let runtime = runtime();

    // Too little free space on the backup drive: refused before the
    // archive is written.
    let (state2, value) = (state.clone(), registered.clone());
    let error = blocking(&runtime, move || loader_switch_backup(&state2, &value, &|_| Some(0)))
        .unwrap_err();
    let error = crate::errors::expected(loader_backup_error(error));
    assert_eq!(error.code, "loader.switchBackupNoSpace");
    assert!(error.params["needed"].as_u64().unwrap() >= BACKUP_SPACE_RESERVE / MIB);
    assert_eq!(error.params["available"], 0);
    assert!(backup_files(&state, &registered.id).is_empty(), "no archive or partial file");
    let (state2, value) = (state.clone(), registered.clone());
    let fits = blocking(&runtime, move || {
        loader_switch_backup(&state2, &value, &|_| Some(u64::MAX))
    })
    .unwrap();
    fs::remove_file(&fits.path).unwrap();

    // A Cancel pressed while the backup runs is the user's Cancel.
    let task = state
        .control
        .begin_with_display("loader", "1.21.1", "更换实例加载器 Survival", "Survival")
        .unwrap();
    state.control.cancel(&task);
    let error = runtime
        .block_on(backup_before_loader_change(&state, &registered))
        .unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "download.cancelled");
    state.control.finish(&task, Some(crate::downloads::CANCELLED));
    assert!(backup_files(&state, &registered.id).is_empty());

    // A directory junction inside the instance, as used to share saves
    // or mods, cannot be backed up, and the error says so.
    #[cfg(windows)]
    {
        let outside = root.path().join("shared-saves");
        fs::create_dir_all(&outside).unwrap();
        let linked = Path::new(&registered.game_directory).join("shared");
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(linked.to_string_lossy().replace('/', r"\"))
            .arg(outside.to_string_lossy().replace('/', r"\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let error = runtime.block_on(backup_before_loader_change(&state, &registered));
        let _ = fs::remove_dir(&linked);
        assert_eq!(
            crate::errors::expected(error.unwrap_err()).code,
            "loader.switchBackupLinks"
        );
        assert!(backup_files(&state, &registered.id).is_empty());
    }
}

#[test]
fn u7_backup_space_estimate_and_free_space_check() {
    let files = [
        FileRecord { relative: "saves/world/level.dat".into(), size: 100 * MIB, sha256: String::new() },
        FileRecord { relative: "mods/create.jar".into(), size: 20 * MIB, sha256: String::new() },
    ];
    let needed = backup_space_needed(&files, 4096);
    assert!(needed >= 120 * MIB + BACKUP_SPACE_RESERVE, "content plus the reserve");
    assert!(needed < 130 * MIB + BACKUP_SPACE_RESERVE, "a bounded overhead");
    assert!(require_backup_space(needed, None).is_ok(), "an unknown free space does not refuse");
    assert!(require_backup_space(needed, Some(needed)).is_ok());
    let refused = require_backup_space(needed, Some(needed - 1)).unwrap_err();
    assert_eq!(
        backup_space_shortfall(&refused),
        Some((needed.div_ceil(MIB), (needed - 1) / MIB))
    );
    #[cfg(windows)]
    assert!(available_space(Path::new(env!("CARGO_MANIFEST_DIR"))).is_some_and(|free| free > 0));
    // The automatic backup reads the real free space; the manual one, which
    // the user asked for, does not refuse on an estimate.
    let source = crate::storage::executable_source(concat!(
        include_str!("../instance_loader.rs"),
        include_str!("../instance_backups.rs"),
    ));
    let body = |name: &str| {
        let (_, rest) = source.split_once(name).expect(name);
        rest.split_once("\n}").expect(name).0.to_owned()
    };
    assert!(body("async fn backup_before_loader_change(")
        .contains("loader_switch_backup(&state, &value, &available_space)"));
    assert!(body("fn loader_switch_backup(").contains("write_backup(state, value, true, free_space)"));
    assert!(body("pub(crate) fn backup_inner(").contains("write_backup(state, value, false, &|_| None)"));
}

#[test]
fn reinstalling_an_inherited_loader_keeps_the_child_profile() {
    let runtime = runtime();
    for (parent, loader, build, requested, recorded) in [
        ("1.20.4-OptiFine_HD_U_I7", "optifine", "HD_U_I7", "HD_U_I7", "HD_U_I7"),
        ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "0.15.11", "0.15.11"),
        ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "latest", "0.15.11"),
        ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "latest", ""),
    ] {
        let (_holder, root, _, state) = conversion_fixture("managed", "1.20.4");
        let state = Arc::new(state);
        let folder = root.join("versions/Custom");
        let path = folder.join("Custom.json");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(root.join("versions").join(parent)).unwrap();
        fs::write(root.join(format!("versions/{parent}/{parent}.json")), json!({
            "id": parent, "inheritsFrom": "1.20.4", "mainClass": "loader.Main", "libraries": [],
            "launcherMetadata": { "loader": loader, "loaderVersion": build }
        }).to_string()).unwrap();
        let original = json!({
            "id": "Custom", "inheritsFrom": parent, "arguments": { "jvm": ["-Dcustom=true"] }
        }).to_string();
        fs::write(&path, &original).unwrap();
        let child = register(&state, build_version_instance(
            "Custom", "Custom", &folder, &root.to_string_lossy(), loader, recorded,
        ).unwrap()).unwrap();
        let change = runtime.block_on(run_loader_switch(
            &state, &child, LoaderSwitchBackup::Required, loader, requested, async {
                if requested == build {
                    assert!(backup_files(&state, &child.id).is_empty());
                }
                Ok((parent.into(), loader.into(), build.into()))
            },
        )).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original, "{loader} {requested}");
        assert_eq!(change.instance.loader_version, build);
        assert!(change.backup_id.is_none());
        assert!(backup_files(&state, &child.id).is_empty());
    }
}

/// `versions/<id>/<id>.json` in `root`.
fn write_version(root: &Path, profile: &Value) -> PathBuf {
    let id = profile["id"].as_str().unwrap();
    let folder = root.join("versions").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("{id}.json")), serde_json::to_vec_pretty(profile).unwrap()).unwrap();
    folder
}

#[test]
fn reinstalling_an_embedded_loader_keeps_the_child_and_every_backup() {
    for (id, loader, build, library) in [
        ("1.20.4-OptiFine_HD_U_I7", "optifine", "HD_U_I7", "optifine:OptiFine:1.20.4_HD_U_I7"),
        ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "net.fabricmc:fabric-loader:0.15.11"),
    ] {
        let (_holder, root, _, state) = conversion_fixture("managed", "1.20.4");
        let state = Arc::new(state);
        let installed = json!({
            "id": id, "inheritsFrom": "1.20.4", "mainClass": "loader.Main", "libraries": [{ "name": library }],
            "launcherMetadata": { "loader": loader, "loaderVersion": build }
        });
        write_version(&root, &installed);
        let mut own = installed.clone();
        own["id"] = "Custom".into();
        own["arguments"] = json!({ "jvm": ["-Dcustom=true"] });
        let folder = write_version(&root, &own);
        let path = folder.join("Custom.json");
        let original = fs::read(&path).unwrap();
        let child = register(&state, build_version_instance(
            "Custom", "Custom", &folder, &root.to_string_lossy(), loader, build,
        ).unwrap()).unwrap();
        for day in 1..=2 {
            dated_switch_backup(&state, &child, &format!("2026-01-0{day}T00:00:00+00:00"));
        }
        let kept = backup_files(&state, &child.id);
        let repair = |install: Value| runtime().block_on(run_loader_switch(
            &state, &child, LoaderSwitchBackup::Required, loader, build, async {
                assert_eq!(backup_files(&state, &child.id), kept, "a repair takes no backup");
                write_version(&root, &install);
                Ok((id.into(), loader.into(), build.into()))
            },
        )).unwrap();
        for _ in 0..2 {
            assert!(repair(installed.clone()).backup_id.is_none());
            assert_eq!(fs::read(&path).unwrap(), original, "{loader}");
        }
        assert_eq!(backup_files(&state, &child.id), kept, "{loader}");

        // The loader's own files follow the repair, the player's options stay.
        let mut repaired = installed.clone();
        repaired["libraries"] = json!([{ "name": library, "sha1": "a" }, { "name": "loader:helper:1" }]);
        assert!(repair(repaired.clone()).backup_id.is_none());
        own["libraries"] = repaired["libraries"].clone();
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(), own, "{loader}");
        assert_eq!(backup_files(&state, &child.id), kept, "{loader}");
    }
}

#[test]
fn follow_c17_scan_repairs_the_build_inherited_from_a_replaced_parent() {
    let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
    let state = Arc::new(state);
    let parent = |build: &str| json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
        "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{build}") }]
    });
    write_version(&root, &parent("0.15.11"));
    let folder = write_version(&root, &json!({ "id": "Custom", "inheritsFrom": "fabric-loader-0.16.9-1.21.1" }));
    let original = fs::read(folder.join("Custom.json")).unwrap();
    let child = register(&state, build_version_instance(
        "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
    ).unwrap()).unwrap();
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime().block_on(run_loader_switch(
            &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
                write_version(&root, &parent("0.16.9"));
                panic!("exit before the installer returns");
            },
        ))
    }));
    assert!(interrupted.is_err());
    assert_eq!(current(&state, &child.id).loader_version, "0.15.11");
    assert_eq!(effective_loader(&child).unwrap().build, "0.16.9");
    sync_version_instances(&state).unwrap();
    assert_eq!(current(&state, &child.id).loader_version, "0.16.9");
    assert_eq!(fs::read(folder.join("Custom.json")).unwrap(), original);
    assert_eq!(backup_files(&state, &child.id).len(), 1);
}

#[test]
fn a_parent_replaced_in_place_keeps_the_switch_backup() {
    let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
    let state = Arc::new(state);
    let parent = |build: &str| json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
        "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{build}") }]
    });
    write_version(&root, &parent("0.15.11"));
    let folder = write_version(&root, &json!({ "id": "Custom", "inheritsFrom": "fabric-loader-0.16.9-1.21.1" }));
    let original = fs::read(folder.join("Custom.json")).unwrap();
    let child = register(&state, build_version_instance(
        "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
    ).unwrap()).unwrap();
    let change = runtime().block_on(run_loader_switch(
        &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
            write_version(&root, &parent("0.16.9"));
            fabric_install()
        },
    )).unwrap();
    let backup = change.backup_id.expect("the instance runs another build now");
    assert_eq!(backup_files(&state, &child.id), [format!("{backup}.zip")]);
    assert_eq!(fs::read(folder.join("Custom.json")).unwrap(), original);
    assert_eq!(change.instance.loader_version, "0.16.9");
}

#[test]
fn a_stale_loader_registration_cannot_discard_a_changed_child_backup() {
    let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
    let state = Arc::new(state);
    let folder = root.join("versions/Custom");
    let path = folder.join("Custom.json");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, br#"{"id":"Custom","inheritsFrom":"1.21.1","custom":true}"#).unwrap();
    let child = register(&state, build_version_instance(
        "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.16.9",
    ).unwrap()).unwrap();
    let change = runtime().block_on(run_loader_switch(
        &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
            let id = "fabric-loader-0.16.9-1.21.1";
            fs::create_dir_all(root.join("versions").join(id)).unwrap();
            fs::write(root.join(format!("versions/{id}/{id}.json")), json!({
                "id": id, "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
                "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
            }).to_string()).unwrap();
            fabric_install()
        },
    )).unwrap();
    let updated: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(updated["mainClass"], "loader.Main");
    let backup = change.backup_id.expect("replacing the child keeps its backup");
    assert_eq!(backup_files(&state, &child.id), [format!("{backup}.zip")]);
}

#[test]
fn u7_reinstalling_the_same_loader_and_version_needs_no_backup() {
    let with = |loader: &str, version: &str| Instance {
        loader: loader.into(),
        loader_version: version.into(),
        ..Instance::default()
    };
    let fabric = with("fabric", "0.16.9");
    assert!(!loader_switch_needs_backup(&fabric, "fabric", "0.16.9"));
    assert!(!loader_switch_needs_backup(&fabric, " Fabric ", " 0.16.9 "));
    for (loader, version) in [
        ("fabric", "0.16.10"),
        ("fabric", "latest"),
        ("fabric", ""),
        ("forge", "0.16.9"),
        ("vanilla", ""),
    ] {
        assert!(loader_switch_needs_backup(&fabric, loader, version), "{loader} {version}");
    }
    let vanilla = with("", "");
    assert!(!loader_switch_needs_backup(&vanilla, "vanilla", ""));
    assert!(loader_switch_needs_backup(&vanilla, "optifine", "HD_U_I7"));
    let optifine = with("optifine", "HD_U_I7");
    assert!(!loader_switch_needs_backup(&optifine, "optifine", "HD_U_I7"));
    assert!(loader_switch_needs_backup(&optifine, "optifine", "HD_U_J1"));
}

#[test]
fn a_switch_to_unsupported_forge_is_refused_before_backup() {
    let root = fixture_folder("loader-switch-unsupported");
    let directory = root.path().join("game/instances/survival");
    fs::create_dir_all(&directory).unwrap();
    for (game, build) in [("1.6.4", None), ("1.7.10", Some(" 10.13.0.1208 "))] {
        let current = build_instance("Survival", game, &directory, "vanilla", "").unwrap();
        let state = fixture_state(root.path(), &current);
        let Err(error) = plan_loader_switch(&state, &current.id, "Forge", build.map(str::to_owned)) else {
            panic!("unsupported Forge was accepted for {game}");
        };
        assert_eq!(error.code, "loader.buildUnsupported");
        assert!(backup_files(&state, &current.id).is_empty());
    }
}

#[test]
fn u7_a_loader_switch_to_optifine_is_refused_before_it_starts() {
    let (_root, state, registered) = loader_switch_fixture("loader-switch-optifine");
    for loader in ["optifine", " OptiFine "] {
        let Err(error) = plan_loader_switch(&state, &registered.id, loader, Some("HD_U_I7".into())) else {
            panic!("{loader} was accepted");
        };
        assert_eq!(error.code, "loader.optifineOnlineUnavailable", "{loader}");
        // The assistant's entry point flattens the error to this text.
        assert_eq!(error.detail.as_deref(), Some(crate::errors::loaders::OPTIFINE_ONLINE_UNAVAILABLE));
    }
    assert!(backup_files(&state, &registered.id).is_empty());
    let plan = plan_loader_switch(&state, &registered.id, "Forge", Some(" 52.0.10 ".into()))
        .map_err(|error| error.code)
        .unwrap();
    assert_eq!(plan.target_loader, "forge");
    assert_eq!(plan.game_version, "1.21.1");
    assert_eq!(plan.requested_version, "52.0.10");
}

#[test]
fn u7_a_loader_switch_backs_up_before_its_install_starts() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_root, state, registered) = loader_switch_fixture("loader-switch-order");
    let runtime = runtime();

    // The install starts only once the backup is on disk, while the
    // registration still names the old loader.
    let started = AtomicBool::new(false);
    let change = runtime
        .block_on(run_loader_switch(
            &state,
            &registered,
            LoaderSwitchBackup::Required,
            "forge",
            "52.0.10",
            async {
                started.store(true, Ordering::SeqCst);
                let files = backup_files(&state, &registered.id);
                assert!(files.len() == 1 && files[0].ends_with(".zip"), "{files:?}");
                assert_eq!(current(&state, &registered.id).loader, "fabric");
                forge_install()
            },
        ))
        .unwrap();
    assert!(started.load(Ordering::SeqCst));
    let backup_id = change.backup_id.expect("the switch names its backup");
    assert_eq!(backup_files(&state, &registered.id), vec![format!("{backup_id}.zip")]);
    assert_eq!(current(&state, &registered.id).version_id, "1.21.1-forge-52.0.10");

    // Reinstalling the loader and version it now has takes no backup.
    let forge = current(&state, &registered.id);
    let change = runtime
        .block_on(run_loader_switch(
            &state,
            &forge,
            LoaderSwitchBackup::Required,
            "forge",
            "52.0.10",
            async { forge_install() },
        ))
        .unwrap();
    assert_eq!(change.backup_id, None);
    assert_eq!(backup_files(&state, &registered.id).len(), 1);

    // A refused backup ends the switch before its install starts, so
    // nothing is downloaded or run, and the old loader stays recorded.
    let fabric = || Ok(("fabric-loader-0.16.9-1.21.1".to_owned(), "fabric".to_owned(), "0.16.9".to_owned()));
    let folder = backup_folder(&state, &registered.id).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    fs::write(&folder, b"not a directory").unwrap();
    let started = AtomicBool::new(false);
    let error = runtime
        .block_on(run_loader_switch(
            &state,
            &forge,
            LoaderSwitchBackup::Required,
            "fabric",
            "0.16.9",
            async {
                started.store(true, Ordering::SeqCst);
                fabric()
            },
        ))
        .unwrap_err();
    assert!(!started.load(Ordering::SeqCst), "the install never started");
    assert_eq!(crate::errors::expected(error).code, "loader.switchBackupFailed");
    assert_eq!(current(&state, &registered.id).loader, "forge");

    // The user's explicit second choice switches without one.
    let change = runtime
        .block_on(run_loader_switch(
            &state,
            &forge,
            LoaderSwitchBackup::SkippedByUser,
            "fabric",
            "0.16.9",
            async { fabric() },
        ))
        .unwrap();
    assert_eq!(change.backup_id, None);
    assert_eq!(change.instance.loader, "fabric");
    fs::remove_file(&folder).unwrap();

    // A Cancel pressed during the backup also ends it before the install.
    let task = state
        .control
        .begin_with_display("loader", "1.21.1", "更换实例加载器 Survival", "Survival")
        .unwrap();
    state.control.cancel(&task);
    let started = AtomicBool::new(false);
    let error = runtime
        .block_on(run_loader_switch(
            &state,
            &change.instance,
            LoaderSwitchBackup::Required,
            "forge",
            "52.0.10",
            async {
                started.store(true, Ordering::SeqCst);
                forge_install()
            },
        ))
        .unwrap_err();
    state.control.finish(&task, Some(crate::downloads::CANCELLED));
    assert!(!started.load(Ordering::SeqCst));
    assert_eq!(crate::errors::expected(error).code, "download.cancelled");
    assert_eq!(current(&state, &registered.id).loader, "fabric");
    assert!(backup_files(&state, &registered.id).is_empty());
}

#[test]
fn u7_only_the_window_can_skip_the_backup() {
    assert_eq!(LoaderSwitchBackup::from_window(None), LoaderSwitchBackup::Required);
    assert_eq!(LoaderSwitchBackup::from_window(Some(false)), LoaderSwitchBackup::Required);
    assert_eq!(LoaderSwitchBackup::from_window(Some(true)), LoaderSwitchBackup::SkippedByUser);

    let source = crate::storage::executable_source(concat!(
        include_str!("../instance_loader.rs"),
        include_str!("../assistant/tools.rs"),
    ));
    let body = |name: &str| {
        let (_, rest) = source.split_once(name).expect(name);
        rest.split_once("\n}").expect(name).0.to_owned()
    };
    // The backup, the install and the metadata write happen in one place.
    // Its helpers are private, so no caller can record a switch without it.
    for (call, count) in [
        ("apply_instance_loader_update(", 2),
        ("record_loader_change(", 2),
        ("backup_before_loader_change(", 2),
        ("run_loader_switch(", 2),
    ] {
        assert_eq!(source.matches(call).count(), count, "{call}");
    }
    assert!(body("async fn record_loader_change(").contains("apply_instance_loader_update("));
    let run = body("pub(crate) async fn run_loader_switch(");
    let backup = run.find("backup_before_loader_change(state, current)").unwrap();
    assert!(backup < run.find("install.await").unwrap());
    let switch = body("async fn switch_instance_loader(");
    assert!(switch.contains("run_loader_switch(") && !switch.contains("install.await"));

    // The assistant and MCP entry point always takes the backup; only the
    // window's command passes the user's choice to skip it.
    let assistant = body("pub(crate) async fn change_instance_loader_for_state(");
    assert!(assistant.contains("switch_instance_loader(app, state, plan, LoaderSwitchBackup::Required)"));
    assert!(!assistant.contains("SkippedByUser") && !assistant.contains("from_window"));
    let window = body("pub async fn change_instance_loader(");
    assert!(window.contains("let backup = LoaderSwitchBackup::from_window(skip_backup);"));
    assert!(window.contains("switch_instance_loader(&app, state.inner(), plan, backup)"));
    assert!(body("pub(crate) fn plan_loader_switch(").contains("crate::optifine::refuse_online_optifine(&target_loader)?"));
}

#[test]
fn u7_an_optifine_import_backs_up_through_the_same_switch() {
    // The OptiFine import into an instance hands its install, unstarted,
    // to the same switch, with the window's choice; only a new version
    // (no instance) awaits it directly.
    let loaders = crate::storage::executable_source(include_str!("../loader_commands.rs"));
    let (_, import) = loaders.split_once("pub async fn install_optifine_installer(").unwrap();
    let (import, _) = import.split_once("\n}").unwrap();
    let switch = import.find("crate::instance_loader::run_loader_switch(").unwrap();
    assert!(import[switch..].contains("crate::instance_loader::LoaderSwitchBackup::from_window(skip_backup),"));
    let patch = import.find("install_optifine_from_jar(").unwrap();
    let no_instance = import.find("let Some(current) = current_instance.as_ref() else {").unwrap();
    let awaits = import.match_indices("install.await").map(|(at, _)| at).collect::<Vec<_>>();
    assert_eq!(awaits.len(), 2, "{awaits:?}");
    assert!(patch < no_instance && no_instance < awaits[0] && awaits[0] < switch && switch < awaits[1]);
}

// Legacy conversion journals start with just an owned profile. A named
// creation would also populate the target with independent game folders.
fn write_conversion_profile(state: &LauncherState, root: &Path, name: &str) {
    let directory = root.join("versions").join(name);
    fs::create_dir(&directory).unwrap();
    crate::instance_profiles::write_instance_profile_at(
        state, root, &directory, name, "1.21.1", "1.21.1", "vanilla",
    ).unwrap();
}

fn conversion_fixture(name: &str, version: &str) -> (StagingDirectory, PathBuf, PathBuf, LauncherState) {
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/conversion-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions").join(version)).unwrap();
    std::fs::write(
        root.join("versions").join(version).join(format!("{version}.json")),
        json!({ "id": version, "type": "release", "mainClass": "net.minecraft.client.main.Main" }).to_string(),
    ).unwrap();
    std::fs::write(
        root.join("versions").join(version).join(format!("{version}.jar")),
        b"client jar",
    ).unwrap();
    let source = root.join("instances").join(name);
    std::fs::create_dir_all(source.join("mods")).unwrap();
    std::fs::create_dir_all(source.join("saves/World")).unwrap();
    std::fs::write(source.join("mods/sodium.jar"), b"mod").unwrap();
    std::fs::write(source.join("saves/World/level.dat"), b"level").unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted {
            config,
            instances: vec![Instance {
                id: name.into(),
                name: "Legacy Pack".into(),
                version_id: version.into(),
                game_directory: source.to_string_lossy().into_owned(),
                kind: "managed".into(),
                loader: "vanilla".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    (holder, root, source, state)
}

fn conversion_journal(
    instance_id: &str,
    source: &Path,
    target: &Path,
    name: &str,
    phase: &str,
) -> ConversionJournal {
    ConversionJournal {
        instance_id: instance_id.into(),
        source: source.to_string_lossy().into_owned(),
        target: target.to_string_lossy().into_owned(),
        name: name.into(),
        game_version: "1.21.1".into(),
        installed_id: "1.21.1".into(),
        loader: "vanilla".into(),
        loader_version: String::new(),
        phase: phase.into(),
        backup_id: String::new(),
        game_folder: String::new(),
        validated: false,
        profile_sha256: None,
    }
}

#[test]
fn c07_conversion_rechecks_the_destination_after_staging() {
    let (_holder, root, source, state) = conversion_fixture("legacy", "1.21.1");
    blocking(&runtime(), move || {
        let result = convert_managed_instance_using(&state, "legacy", Some("Pack"), |dir, name, bytes| {
            crate::instance_profiles::write_instance_profile_bytes(dir, name, bytes)?;
            let folder = backup_folder(&state, "other")?;
            fs::create_dir_all(&folder).unwrap();
            let parked = Instance {
                id: "other".into(),
                game_directory: root.join("versions/Pack").to_string_lossy().into_owned(),
                ..Default::default()
            };
            write_intent(&folder, &RestoreIntent {
                token: Uuid::new_v4(),
                kind: RestoreKind::PackUpdate,
                before: parked.clone(),
                after: parked,
                original: None,
                selected: RestoreIdentity { id: Uuid::new_v4(), manifest_sha256: "0".repeat(64) },
            })
        });
        assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
        assert!(source.join("mods/sodium.jar").is_file());
        assert!(!root.join("versions/Pack").exists());
        assert!(read_conversion_journal(&state, "legacy").unwrap().is_none());
    });
}

#[test]
fn conversion_partial_profile_never_blocks_the_original() {
    let (_holder, root, source, state) = conversion_fixture("partial", "1.21.1");
    blocking(&runtime(), move || {
        let error = convert_managed_instance_using(&state, "partial", Some("Pack"), |dir, name, bytes| {
            fs::write(dir.join(format!("{name}.json")), &bytes[..4]).unwrap();
            Err("disk full".into())
        }).unwrap_err();
        assert!(error.contains("disk full"));
        assert!(!root.join("versions/Pack/Pack.json").exists());
        recover_pending_conversions(&state);
        require_no_pending_restore(&state, "partial").unwrap();
        assert!(!root.join("versions/Pack").exists());
        assert!(source.join("saves/World/level.dat").is_file());
        convert_managed_instance_inner(&state, "partial", Some("Pack")).unwrap();
    });
}

#[test]
fn conversion_rejects_reserved_source_entries_before_journaling() {
    blocking(&runtime(), move || {
        for reserved in ["pack.JSON", "Pack.jar", ".voxelight-client/Pack.jar", "Pack.json.backup-1327d38c-e5a9-4e36-a787-29e312364222"] {
            let (_holder, root, source, state) = conversion_fixture("conflict", "1.21.1");
            let path = source.join(reserved);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"user file").unwrap();
            let before = collect_files(&source).unwrap();
            let error = convert_managed_instance_inner(&state, "conflict", Some("Pack")).unwrap_err();
            assert!(error.contains(reserved), "{error}");
            let error = crate::errors::expected(error);
            assert_eq!(error.code, "instance.conversionConflict");
            assert_eq!(error.params["file"], reserved);
            assert!(read_conversion_journal(&state, "conflict").unwrap().is_none());
            assert!(!root.join("versions/Pack").exists());
            assert_eq!(collect_files(&source).unwrap(), before);
        }
    });
}

#[test]
fn conversion_rejects_a_directory_named_like_the_generated_profile() {
    let (_holder, root, source, state) = conversion_fixture("directory", "1.21.1");
    fs::create_dir(source.join("Legacy Pack.json")).unwrap();
    blocking(&runtime(), move || {
        let error = convert_managed_instance_inner(&state, "directory", None).unwrap_err();
        assert!(error.contains("Legacy Pack.json"));
        assert!(read_conversion_journal(&state, "directory").unwrap().is_none());
        assert!(!root.join("versions/Legacy Pack").exists());
        assert!(source.join("mods/sodium.jar").is_file());
    });
}

#[test]
fn conversion_recovery_takes_the_operation_lock_before_reading() {
    let (_holder, _, _, state) = conversion_fixture("busy", "1.21.1");
    fs::write(conversion_journal_path(&state, "busy").unwrap(), b"invalid").unwrap();
    let _guard = state.operation.try_lock().unwrap();
    assert_eq!(recover_conversion_inner(&state, "busy").unwrap_err(),
        "已有安装或启动准备任务运行，请等待完成");
}

#[test]
fn stale_prepared_conversion_cannot_remove_a_registered_version() {
    let (_holder, root, source, state) = conversion_fixture("registered", "1.21.1");
    let target = root.join("versions/Converted");
    write_conversion_profile(&state, &root, "Converted");
    let journal = conversion_journal("registered", &source, &target, "Converted", "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    state.update(|data| {
        let registered = &mut data.instances[0];
        registered.kind = "version".into();
        registered.version_id = journal.name.clone();
        registered.game_directory = journal.target.clone();
        registered.game_folder = root.to_string_lossy().into_owned();
        Ok(())
    }).unwrap();
    let _ = recover_conversion_inner(&state, "registered");
    assert!(target.join("Converted.json").is_file());
}

#[test]
fn conversion_retry_finishes_the_original_move_before_choosing_a_name() {
    let (_holder, root, source, state) = conversion_fixture("retry", "1.21.1");
    let target = root.join("versions/First");
    fs::create_dir_all(source.join(".launcher-temp")).unwrap();
    fs::write(source.join(".launcher-temp/user"), b"keep").unwrap();
    write_conversion_profile(&state, &root, "First");
    fs::rename(source.join("saves"), target.join("saves")).unwrap();
    let mut journal = conversion_journal("retry", &source, &target, "First", "moving");
    journal.validated = true;
    write_conversion_journal(&state, &journal).unwrap();
    let state = Arc::new(state);
    let worker = state.clone();
    let recovered = blocking(&runtime(), move || convert_managed_instance_inner(&worker, "retry", None)).unwrap();
    assert_eq!(recovered.version_id, "First");
    assert!(target.join("saves/World/level.dat").is_file());
    assert!(target.join("mods/sodium.jar").is_file());
    assert_eq!(fs::read(target.join(".launcher-temp/user")).unwrap(), b"keep");
    assert!(read_conversion_journal(&state, "retry").unwrap().is_none());
}

#[test]
fn a_taken_full_length_name_stays_within_the_folder_rules() {
    let (_holder, root, _source, state) = conversion_fixture("long", "1.21.1");
    let name = "a".repeat(64);
    fs::create_dir_all(root.join("versions").join(&name)).unwrap();
    let mut current = state.snapshot().unwrap().instances.remove(0);
    current.name = name.clone();
    let chosen = conversion_target_name(&root, &current, "1.21.1", None).unwrap();
    assert_eq!(chosen, format!("{}-2", "a".repeat(62)));
    assert!(crate::storage::validate_version_folder_name(&chosen).is_ok());
}

#[test]
fn pending_operations_refuse_manual_backups_and_personal_exports() {
    let (_holder, root, source, state) = conversion_fixture("unfinished", "1.21.1");
    let state = Arc::new(state);
    let journal = conversion_journal("unfinished", &source, &root.join("versions/Pack"), "Pack", "moving");
    write_conversion_journal(&state, &journal).unwrap();
    let runtime = runtime();
    for pending in [crate::errors::CONVERSION_PENDING, crate::errors::RESTORE_PENDING] {
        let worker = state.clone();
        let output = root.join("export.zip");
        let manual = runtime.block_on(backup_instance_for_state(&state, "unfinished".into()));
        let export = blocking(&runtime, move || export_zip_inner(&worker, "unfinished", output.to_str().unwrap()));
        assert_eq!((manual.err(), export.err()), (Some(pending.into()), Some(pending.into())));
        assert!(!root.join("export.zip").exists());
        assert!(!backup_files(&state, "unfinished").iter().any(|name| name.ends_with(".zip")));
        clear_conversion_journal(&state, "unfinished").unwrap();
        let folder = backup_folder(&state, "unfinished").unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
    }
}

#[test]
fn pending_conversion_excludes_the_target_from_scans_and_registration() {
    let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
    let target = root.join("versions/First");
    write_conversion_profile(&state, &root, "First");
    let journal = conversion_journal("original", &source, &target, "First", "moving");
    write_conversion_journal(&state, &journal).unwrap();
    let report = sync_version_instances_reporting(&state).unwrap();
    assert!(!state.snapshot().unwrap().instances.iter().any(|item| item.version_id == "First"));
    assert!(!report.active_versions.iter().any(|item| item.id == "First"));
    assert!(report.active_versions.iter().any(|item| item.id == "1.21.1"));
    let alias = build_version_instance("First", "first", &target, root.to_str().unwrap(), "vanilla", "").unwrap();
    assert_eq!(register_version_instance(&state, alias).unwrap_err(), crate::errors::CONVERSION_PENDING);
}

#[test]
fn pending_conversion_blocks_version_only_launch_and_resource_writes() {
    let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
    let journal = conversion_journal("original", &source, &root.join("versions/First"), "First", "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    for isolated in [true, false] {
        state.update(|data| { data.config.version_isolation = isolated; Ok(()) }).unwrap();
        let launch = runtime().block_on(async {
            let task = state.control.reserve_launch("First", None).unwrap();
            crate::game_launch::with_launch_preparation(&state, &task, "First", None, |_| async { Ok(()) }).await
        });
        assert_eq!(launch.unwrap_err(), crate::errors::CONVERSION_PENDING);
        let write = crate::resource_deletion::require_resource_stopped(&state, "first", None).unwrap_err();
        assert_eq!(write.code, "instance.conversionPending");
    }
}

#[test]
fn an_unreadable_conversion_record_blocks_only_its_own_instance() {
    let (_holder, _root, _source, state) = conversion_fixture("damaged", "1.21.1");
    let other = state.update(|data| {
        let mut other = data.instances[0].clone();
        other.id = "other".into();
        other.game_directory = format!("{}-other", other.game_directory);
        data.instances.push(other.clone());
        Ok(other)
    }).unwrap();
    fs::write(conversion_journal_path(&state, "damaged").unwrap(), b"{").unwrap();
    assert_eq!(require_no_pending_restore(&state, "damaged").unwrap_err(), crate::errors::CONVERSION_PENDING);
    require_no_pending_restore(&state, &other.id).unwrap();
    sync_version_instances(&state).unwrap();
}

#[test]
fn a_complete_version_does_not_depend_on_the_jar_it_was_copied_from() {
    let (_holder, root, _source, _state) = conversion_fixture("complete", "1.21.1");
    let write = |name: &str, profile: Value| {
        fs::create_dir_all(root.join("versions").join(name)).unwrap();
        fs::write(root.join(format!("versions/{name}/{name}.json")), profile.to_string()).unwrap();
    };
    write("Complete", json!({
        "id": "Complete", "jar": "1.21.1", "clientVersion": "1.21.1", "mainClass": "loader.Main", "libraries": [],
        "assetIndex": { "id": "17" },
        "arguments": { "game": ["--username", "${auth_player_name}"] }
    }));
    write("Child", json!({ "id": "Child", "jar": "1.21.1" }));
    assert_eq!(version_dependants(&root, "1.21.1").unwrap(), ["Child"]);
}

#[cfg(windows)]
#[test]
fn a_linked_version_folder_counts_as_a_dependant() {
    let (holder, root, _source, _state) = conversion_fixture("linked", "1.21.1");
    let real = holder.path().join("elsewhere");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("Child.json"), br#"{"id":"Child","inheritsFrom":"1.21.1"}"#).unwrap();
    junction(&root.join("versions/Child"), &real);
    assert_eq!(version_dependants(&root, "1.21.1").unwrap(), ["Child"]);
}

#[test]
fn pending_conversion_reserves_the_folder_before_publication() {
    let (_holder, root, source, state) = conversion_fixture("reserved", "1.21.1");
    let target = root.join("versions/First");
    let journal = conversion_journal("reserved", &source, &target, "First", "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    let result = crate::instance_creation::create_instance_from_version_impl(
        &state, Some("First".into()), "1.21.1".into(), None,
    );
    assert_eq!(result.unwrap_err(), crate::errors::CONVERSION_PENDING);
    assert!(!target.exists());
}

#[test]
fn pending_conversion_blocks_version_only_world_changes() {
    let (_holder, root, source, state) = conversion_fixture("reserved", "1.21.1");
    let target = root.join("versions/First");
    let journal = conversion_journal("reserved", &source, &target, "First", "moving");
    write_conversion_journal(&state, &journal).unwrap();
    state.update(|data| { data.config.version_isolation = true; Ok(()) }).unwrap();
    let result = runtime().block_on(crate::datapacks::toggle_world_datapack_for_state(
        &Arc::new(state), "First".into(), None, "World".into(), "file.zip".into(),
    ));
    assert_eq!(result.unwrap_err(), crate::errors::CONVERSION_PENDING);
}

#[test]
fn pending_conversion_blocks_an_existing_alias_and_waits_for_its_game() {
    let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
    let target = root.join("versions/First");
    write_conversion_profile(&state, &root, "First");
    let mut journal = conversion_journal("original", &source, &target, "First", "moving");
    journal.validated = true;
    let alias = build_version_instance("First", "First", &target, root.to_str().unwrap(), "vanilla", "").unwrap();
    register_version_instance(&state, alias.clone()).unwrap();
    write_conversion_journal(&state, &journal).unwrap();
    assert_eq!(require_no_pending_restore(&state, &alias.id).unwrap_err(), crate::errors::CONVERSION_PENDING);
    state.games.fixture_running_directory(&target, Some(&alias.id));
    assert!(recover_conversion_inner(&state, "original").is_err());
    assert!(convert_managed_instance_inner(&state, "original", None).is_err());
    assert!(source.join("saves/World/level.dat").is_file());
}

#[test]
fn pending_conversion_blocks_launch_edits_and_deletion() {
    let (_holder, root, source, state) = conversion_fixture("pending", "1.21.1");
    let journal = conversion_journal("pending", &source, &root.join("versions/First"), "First", "moving");
    write_conversion_journal(&state, &journal).unwrap();
    assert!(require_no_pending_restore(&state, "pending").is_err());
    assert!(crate::instance_removal::delete_instance_inner(&state, "pending", true, true).is_err());
    assert!(source.join("saves/World/level.dat").exists());
}

#[test]
fn legacy_conversion_preserves_an_unverified_jar() {
    let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
    let target = root.join("versions/First");
    write_conversion_profile(&state, &root, "First");
    let journal = conversion_journal("original", &source, &target, "First", "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    fs::write(target.join("First.jar"), b"user copy").unwrap();
    recover_pending_conversions(&state);
    assert_eq!(fs::read(target.join("First.jar")).unwrap(), b"user copy");
    assert!(conversion_journal_path(&state, "original").unwrap().is_file());
    fs::remove_file(target.join("First.jar")).unwrap();
    recover_conversion_inner(&state, "original").unwrap();
    assert!(!target.exists());
}

#[test]
fn prepared_conversion_recognizes_the_hash_before_ownership_is_saved() {
    let (_holder, root, source, state) = conversion_fixture("published", "1.21.1");
    let target = root.join("versions/First");
    let journal = conversion_journal("published", &source, &target, "First", "prepared");
    let bytes = serde_json::to_vec_pretty(&crate::instance_profiles::instance_profile_value(
        &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap()).unwrap();
    let mut saved = serde_json::to_value(journal).unwrap();
    saved["profileSha256"] = json!(sha256_bytes(&bytes));
    fs::write(conversion_journal_path(&state, "published").unwrap(), saved.to_string()).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("First.json"), b"changed").unwrap();
    assert!(recover_conversion_inner(&state, "published").is_err());
    fs::write(target.join("First.json"), bytes).unwrap();
    fs::write(target.join("First.jar"), b"unrelated").unwrap();
    assert!(recover_conversion_inner(&state, "published").is_err());
    assert_eq!(fs::read(target.join("First.jar")).unwrap(), b"unrelated");
    fs::remove_file(target.join("First.jar")).unwrap();
    recover_conversion_inner(&state, "published").unwrap();
    assert!(!target.exists());
    assert!(source.join("saves/World/level.dat").is_file());
}

#[test]
fn a_prepared_conversion_without_a_folder_only_clears_its_journal() {
    let (_holder, root, source, state) = conversion_fixture("prepared-empty", "1.21.1");
    let name = "Prepared Empty";
    let target = root.join("versions").join(name);
    let journal = conversion_journal("prepared-empty", &source, &target, name, "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    let recovered = recover_conversion_inner(&state, "prepared-empty").unwrap();
    assert_eq!(recovered.kind, "managed");
    assert!(source.join("mods/sodium.jar").is_file());
    assert!(!target.exists());
    assert!(read_conversion_journal(&state, "prepared-empty").unwrap().is_none());

    // A crash after creating the folder but before writing its profile
    // leaves an empty folder; the prepared phase removes it.
    std::fs::create_dir_all(&target).unwrap();
    write_conversion_journal(&state, &journal).unwrap();
    let recovered = recover_conversion_inner(&state, "prepared-empty").unwrap();
    assert_eq!(recovered.kind, "managed");
    assert!(!target.exists());
    assert!(source.join("mods/sodium.jar").is_file());
    assert!(read_conversion_journal(&state, "prepared-empty").unwrap().is_none());
}

#[test]
fn a_prepared_conversion_rolls_back_the_empty_folder_it_created() {
    let (_holder, root, source, state) = conversion_fixture("prepared-created", "1.21.1");
    let name = "Prepared Created";
    let target = root.join("versions").join(name);
    write_conversion_profile(&state, &root, name);
    assert!(target.join(format!("{name}.json")).is_file());
    let journal =
        conversion_journal("prepared-created", &source, &target, name, "prepared");
    write_conversion_journal(&state, &journal).unwrap();
    let recovered = recover_conversion_inner(&state, "prepared-created").unwrap();
    assert_eq!(recovered.kind, "managed", "the record never switched");
    assert!(!target.exists(), "the folder the prepared phase created is removed");
    assert!(source.join("mods/sodium.jar").is_file());
    assert!(read_conversion_journal(&state, "prepared-created").unwrap().is_none());
}

#[test]
fn conversion_recovery_uses_the_journal_target_after_a_folder_switch() {
    let (holder, root, source, state) = conversion_fixture("switched", "1.21.1");
    let name = "Switched Pack";
    let target = root.join("versions").join(name);
    write_conversion_profile(&state, &root, name);
    std::fs::create_dir_all(target.join("mods")).unwrap();
    std::fs::rename(source.join("mods/sodium.jar"), target.join("mods/sodium.jar")).unwrap();
    // The user switches to another configured folder before the next start.
    let other = holder.path().join("other-game");
    std::fs::create_dir_all(other.join("versions")).unwrap();
    state
        .update(|data| {
            data.config.game_folders.push(crate::models::GameFolder {
                path: other.to_string_lossy().into_owned(),
                label: "Other".into(),
                active: true,
                ..Default::default()
            });
            data.config.game_directory = other.to_string_lossy().into_owned();
            data.config.normalize_game_folders();
            Ok(())
        })
        .unwrap();
    let journal = conversion_journal("switched", &source, &target, name, "moving");
    write_conversion_journal(&state, &journal).unwrap();
    let recovered = recover_conversion_inner(&state, "switched").unwrap();
    let expected_root = crate::instance_guards::normalized_folder_identity(&root.to_string_lossy());
    assert_eq!(
        crate::instance_guards::normalized_folder_identity(&recovered.game_folder),
        expected_root,
        "the record follows the journal target, not the now-active folder"
    );
    assert!(!source.exists());
    assert!(target.join("mods/sodium.jar").is_file());
    assert!(target.join("saves/World/level.dat").is_file());
    assert!(read_conversion_journal(&state, "switched").unwrap().is_none());
    assert_eq!(
        crate::instance_guards::normalized_folder_identity(
            &state.snapshot().unwrap().config.game_directory
        ),
        crate::instance_guards::normalized_folder_identity(&other.to_string_lossy()),
        "the active folder is untouched"
    );
}

#[test]
fn conversion_recovery_refuses_a_foreign_folder_with_the_same_name() {
    let (_holder, root, source, state) = conversion_fixture("foreign", "1.21.1");
    let name = "Foreign Pack";
    let target = root.join("versions").join(name);
    std::fs::create_dir_all(&target).unwrap();
    let foreign = serde_json::json!({ "id": name, "inheritsFrom": "1.21.1" }).to_string();
    std::fs::write(target.join(format!("{name}.json")), &foreign).unwrap();
    let journal = conversion_journal("foreign", &source, &target, name, "moving");
    write_conversion_journal(&state, &journal).unwrap();
    let error = recover_conversion_inner(&state, "foreign").unwrap_err();
    assert!(error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX), "{error}");
    assert_eq!(
        std::fs::read_to_string(target.join(format!("{name}.json"))).unwrap(),
        foreign,
        "the foreign profile is untouched"
    );
    assert!(source.join("mods/sodium.jar").is_file());
    assert!(read_conversion_journal(&state, "foreign").unwrap().is_some());

    // Even a prepared journal may not delete a folder that is not ours.
    let mut prepared = journal.clone();
    prepared.phase = "prepared".into();
    write_conversion_journal(&state, &prepared).unwrap();
    let error = recover_conversion_inner(&state, "foreign").unwrap_err();
    assert!(error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX), "{error}");
    assert!(target.join(format!("{name}.json")).is_file());
    assert!(source.exists());
    assert!(read_conversion_journal(&state, "foreign").unwrap().is_some());
}

#[test]
fn conversion_keeps_the_chain_to_a_complete_custom_base() {
    let (_holder, root, _, state) = conversion_fixture("managed", "Child");
    let write = |id: &str, profile: Value| {
        fs::create_dir_all(root.join("versions").join(id)).unwrap();
        fs::write(root.join(format!("versions/{id}/{id}.json")), profile.to_string()).unwrap();
    };
    write("CustomBase", json!({
        "id": "CustomBase", "clientVersion": "1.20.4", "mainClass": "loader.Main",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }],
        "arguments": { "game": ["--username", "${auth_player_name}"], "jvm": ["-Dbase=true"] }
    }));
    // The installed chain already uses all sixteen levels.
    let mut parent = "CustomBase".to_owned();
    for level in 1..=13 {
        let id = format!("Layer{level}");
        write(&id, json!({ "id": id, "inheritsFrom": parent }));
        parent = id;
    }
    write("Middle", json!({ "id": "Middle", "inheritsFrom": parent }));
    write("Child", json!({ "id": "Child", "inheritsFrom": "Middle", "arguments": { "jvm": ["-Dchild=true"] } }));
    assert_eq!(crate::version_context::version_context(&root, "Child").unwrap().0, "CustomBase");
    state.update(|data| {
        data.instances[0].loader = "fabric".into();
        data.instances[0].loader_version = "0.15.11".into();
        Ok(())
    }).unwrap();
    blocking(&runtime(), move || convert_managed_instance_inner(&state, "managed", Some("Converted"))).unwrap();
    assert!(version_dependants(&root, "Middle").unwrap().contains(&"Converted".to_owned()));
    assert_eq!(crate::version_context::version_context(&root, "Converted").unwrap().0, "CustomBase");
    assert_eq!(crate::version_context::minecraft_context(&root, "Converted").unwrap().0, "1.20.4");
    let metadata = crate::version_profiles::resolve_local_metadata(&root, "Converted").unwrap();
    assert_eq!(metadata["arguments"]["jvm"], json!(["-Dbase=true", "-Dchild=true"]));
}

#[test]
fn copy_reservations_keep_a_converted_folder_separate_after_refresh_and_retry() {
    let id = Uuid::new_v4().to_string();
    let (holder, root, _, state) = conversion_fixture(&id, "1.21.1");
    let runtime = runtime();
    let state = Arc::new(state);
    let worker = state.clone();
    let old = blocking(&runtime, move || {
        convert_managed_instance_inner(&worker, &id, Some("Aurora Copy"))
    }).unwrap();
    crate::instance_isolation::set_instance_isolation_inner(&state, &old.id, false, false).unwrap();
    let away = holder.path().join("away");
    let original = root.join("versions/Aurora Copy");
    fs::rename(&original, &away).unwrap();
    write_version(&root, &json!({"id": "Aurora", "inheritsFrom": "1.21.1"}));
    sync_version_instances(&state).unwrap();
    let before = state.snapshot().unwrap();
    assert!(current(&state, &old.id).folder_missing_since.is_some());
    let source = before.instances.iter().find(|item| item.version_id == "Aurora").unwrap().id.clone();
    let copy = runtime.block_on(crate::instance_creation::copy_instance_inner(&state, &source, None)).unwrap();
    assert_eq!(copy.version_id, "Aurora Copy-2");
    assert!(!original.exists());
    sync_version_instances(&state).unwrap();
    assert!(current(&state, &old.id).folder_missing_since.is_some());

    // A crash after publication but before registration leaves the new files
    // on disk with only the pre-copy state. A scan must not revive Shared.
    drop(state);
    let restarted = Arc::new(LauncherState::test_fixture(
        holder.path().join("restart"), before, crate::storage::test_client(),
    ));
    sync_version_instances(&restarted).unwrap();
    assert!(current(&restarted, &copy.id).isolated);
    assert!(current(&restarted, &old.id).folder_missing_since.is_some());
    let retry = runtime.block_on(crate::instance_creation::copy_instance_inner(&restarted, &source, None)).unwrap();
    assert_eq!(retry.version_id, "Aurora Copy-3");
    fs::rename(&away, &original).unwrap();
    sync_version_instances(&restarted).unwrap();
    let restored = current(&restarted, &old.id);
    assert!(restored.folder_missing_since.is_none());
    assert!(!restored.isolated);
    assert_eq!(fs::read(original.join("saves/World/level.dat")).unwrap(), b"level");
    for record in [restored, copy, retry] {
        let snapshot = restarted.snapshot().unwrap();
        let mut matches = snapshot.instances.iter().filter(|item| item.version_id == record.version_id);
        assert_eq!(matches.next().unwrap().id, record.id);
        assert!(matches.next().is_none());
    }
}

#[test]
fn a_managed_instance_converts_with_a_backup_and_moves_its_game_data() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_holder, root, source, state) = conversion_fixture("managed", "1.21.1");
    let state = Arc::new(state);
    let converted = runtime.block_on(async {
        let worker = state.clone();
        tokio::task::spawn_blocking(move || {
            convert_managed_instance_inner(&worker, "managed", None)
        })
        .await
        .unwrap()
        .unwrap()
    });
    assert_eq!(converted.kind, "version");
    assert_eq!(converted.version_id, "Legacy Pack");
    assert!(converted.isolated);
    let target = root.join("versions/Legacy Pack");
    assert_eq!(
        crate::storage::canonical_game_directory(Path::new(&converted.game_directory)).unwrap(),
        crate::storage::canonical_game_directory(&target).unwrap()
    );
    assert!(!source.exists(), "the old managed folder is removed after the move");
    assert!(target.join("mods/sodium.jar").is_file());
    assert!(target.join("saves/World/level.dat").is_file());
    let profile: serde_json::Value =
        serde_json::from_slice(&std::fs::read(target.join("Legacy Pack.json")).unwrap()).unwrap();
    assert_eq!(profile["id"], "Legacy Pack");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    let backups = crate::parts::file_count(state.data_dir.join("instance-backups/managed"));
    assert_eq!(backups, 1, "a backup was written before the conversion");
    assert!(read_conversion_journal(&state, "managed").unwrap().is_none());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn the_backup_taken_before_a_conversion_is_not_restored_in_place() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_holder, root, _source, state) = conversion_fixture("managed", "1.21.1");
    let state = Arc::new(state);
    let worker = state.clone();
    let converted = blocking(&runtime, move || convert_managed_instance_inner(&worker, "managed", None)).unwrap();
    let folder = backup_folder(&state, "managed").unwrap();
    let history = backup_history(&folder, "managed").unwrap();
    assert_eq!(history.backups.len(), 1);
    let conversion_backup = history.backups[0].id.clone();
    let target = root.join("versions/Legacy Pack");
    let profile = fs::read(target.join("Legacy Pack.json")).unwrap();
    let files = collect_files(&target).unwrap();

    let worker = state.clone();
    let error = blocking(&runtime, move || restore_inner(&worker, "managed", &conversion_backup).err().unwrap());
    assert_eq!(error.code, "backup.kindMismatch");
    let current = instance(&state.snapshot().unwrap(), "managed").unwrap();
    assert!(same_instance(&current, &converted).unwrap(), "the record is unchanged");
    assert_eq!(fs::read(target.join("Legacy Pack.json")).unwrap(), profile);
    assert_eq!(collect_files(&target).unwrap(), files, "the folder is unchanged");
    assert!(read_intent(&folder).unwrap().is_none(), "no restore was started");
    assert_eq!(backup_history(&folder, "managed").unwrap().backups.len(), 1, "no pre-restore backup");

    // A backup of the converted instance itself still restores in place.
    let (worker, record) = (state.clone(), current.clone());
    let own = blocking(&runtime, move || backup_inner(&worker, &record).unwrap());
    fs::write(target.join("mods/added.jar"), b"added later").unwrap();
    let worker = state.clone();
    let restored = blocking(&runtime, move || restore_inner(&worker, "managed", &own.id).ok().unwrap());
    assert_eq!((restored.instance.kind.as_str(), restored.instance.version_id.as_str()), ("version", "Legacy Pack"));
    assert!(!target.join("mods/added.jar").exists());
    assert_eq!(fs::read(target.join("Legacy Pack.json")).unwrap(), profile);
}

#[test]
fn n5_conversion_keeps_the_configured_slash_variant_in_the_record() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (_holder, root, _source, state) = conversion_fixture("slash", "1.21.1");
    let configured = root.to_string_lossy().replace('\\', "/");
    state
        .update(|data| {
            data.config.game_directory = configured.clone();
            for folder in &mut data.config.game_folders {
                folder.path = configured.clone();
            }
            data.config.normalize_game_folders();
            Ok(())
        })
        .unwrap();
    let state = Arc::new(state);
    let converted = runtime.block_on(async {
        let worker = state.clone();
        tokio::task::spawn_blocking(move || {
            convert_managed_instance_inner(&worker, "slash", None)
        })
        .await
        .unwrap()
        .unwrap()
    });
    assert_eq!(
        converted.game_folder, configured,
        "the record stores the exact configured spelling the scan compares"
    );
    sync_version_instances(&state).unwrap();
    let matches: Vec<_> = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .filter(|instance| instance.version_id == "Legacy Pack")
        .collect();
    assert_eq!(matches.len(), 1, "the slash variant is the same game folder, not a duplicate");
    assert_eq!(matches[0].game_folder, configured);
}

/// A directory junction like the common `%APPDATA%\.minecraft` -> `D:\mc`.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", &text(link), &text(target)])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
}

/// Configure the junction spelling as the only game folder, exactly as a
/// user who picked `%APPDATA%\.minecraft` would have it.
#[cfg(windows)]
fn use_junction_spelling(holder: &StagingDirectory, root: &Path, state: &LauncherState) -> String {
    let link = holder.path().join("linked-minecraft");
    junction(&link, root);
    let spelling = link.to_string_lossy().replace('/', "\\");
    state
        .update(|data| {
            data.config.game_directory = spelling.clone();
            data.config.game_folders = vec![crate::models::GameFolder {
                path: spelling.clone(),
                label: String::new(),
                active: true,
                ..Default::default()
            }];
            data.config.normalize_game_folders();
            Ok(())
        })
        .unwrap();
    spelling
}

#[test]
#[cfg(windows)]
fn m3_a_junctioned_game_folder_converts_and_keeps_its_configured_spelling() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (holder, root, source, state) = conversion_fixture("junction", "1.21.1");
    let spelling = use_junction_spelling(&holder, &root, &state);
    let state = Arc::new(state);
    let converted = runtime.block_on(async {
        let worker = state.clone();
        tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "junction", None))
            .await
            .unwrap()
    })
    .unwrap();
    assert_eq!(converted.kind, "version");
    assert_eq!(converted.game_folder, spelling, "the record keeps the configured junction spelling");
    let target = root.join("versions/Legacy Pack");
    assert!(target.join("mods/sodium.jar").is_file());
    assert!(target.join("saves/World/level.dat").is_file());
    assert!(!source.exists());
    assert!(read_conversion_journal(&state, "junction").unwrap().is_none(), "nothing is left to retry");
    sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    let records: Vec<_> = snapshot
        .instances
        .iter()
        .filter(|instance| instance.version_id == "Legacy Pack")
        .collect();
    assert_eq!(records.len(), 1, "the scan finds the converted record, not a second one");
    assert_eq!(records[0].id, "junction");
    assert!(crate::instance_profiles::active_folder_instances(&snapshot)
        .iter()
        .any(|instance| instance.id == "junction"));

    // A record that spells its own folder through the junction converts
    // too: only the configured root follows the link.
    let second = root.join("instances/second");
    std::fs::create_dir_all(second.join("saves/Other")).unwrap();
    std::fs::write(second.join("saves/Other/level.dat"), b"other level").unwrap();
    state
        .update(|data| {
            data.instances.push(Instance {
                id: "second".into(),
                name: "Second Pack".into(),
                version_id: "1.21.1".into(),
                game_directory: format!(r"{spelling}\instances\second"),
                kind: "managed".into(),
                loader: "vanilla".into(),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    let converted = runtime
        .block_on(async {
            let worker = state.clone();
            tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "second", None))
                .await
                .unwrap()
        })
        .unwrap();
    assert_eq!(converted.game_folder, spelling);
    assert!(root.join("versions/Second Pack/saves/Other/level.dat").is_file());
    assert!(!second.exists());
    assert!(read_conversion_journal(&state, "second").unwrap().is_none());
}

#[test]
#[cfg(windows)]
fn m3_an_earlier_half_done_junction_conversion_is_cleaned_up_once() {
    let (holder, root, source, state) = conversion_fixture("stuck", "1.21.1");
    let spelling = use_junction_spelling(&holder, &root, &state);
    // What an earlier version left: the profile and a "moving" journal
    // that names the junction, then a refused folder check before any
    // data moved. Its next scan registered the profile-only folder.
    let name = "Legacy Pack";
    let target = root.join("versions").join(name);
    write_conversion_profile(&state, &root, name);
    let mut journal = conversion_journal("stuck", &source, &target, name, "moving");
    journal.game_folder = spelling.clone();
    // Seed the placeholder an older scan had already registered.
    sync_version_instances(&state).unwrap();
    write_conversion_journal(&state, &journal).unwrap();
    sync_version_instances(&state).unwrap();
    assert!(!visible_instances(&state.snapshot().unwrap()).iter().any(|item| item.version_id == name));
    assert!(state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .any(|instance| instance.id != "stuck" && instance.version_id == name));

    recover_pending_conversions(&state);
    assert!(read_conversion_journal(&state, "stuck").unwrap().is_none(), "recovery stops retrying");
    assert!(!target.exists(), "the profile-only folder is removed");
    assert!(source.join("mods/sodium.jar").is_file(), "the game data never moved");
    let snapshot = state.snapshot().unwrap();
    assert!(
        !snapshot.instances.iter().any(|instance| instance.version_id == name),
        "the placeholder record is gone"
    );
    let managed = snapshot.instances.iter().find(|instance| instance.id == "stuck").unwrap();
    assert_eq!(managed.kind, "managed");
    // A second start has nothing left to do, and the conversion now works.
    recover_pending_conversions(&state);
    let state = Arc::new(state);
    let converted = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async {
            let worker = state.clone();
            tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "stuck", None))
                .await
                .unwrap()
        })
        .unwrap();
    assert_eq!(converted.game_folder, spelling);
    assert!(target.join("mods/sodium.jar").is_file());
}

#[test]
fn n9_conversion_refuses_an_official_name_and_conversion_is_not_attempted() {
    let (_holder, root, source, state) = conversion_fixture("official", "1.21.1");
    let manifest = serde_json::json!({
        "latest": { "release": "1.19.4", "snapshot": "1.19.4" },
        "versions": [{
            "id": "1.19.4", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/a/1.19.4.json",
            "sha1": "a".repeat(40)
        }]
    });
    std::fs::write(state.data_dir.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    let error = convert_managed_instance_inner(&state, "official", Some("1.19.4")).unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.officialVersionName");
    assert!(source.exists(), "nothing was moved");
    assert!(!root.join("versions/1.19.4").exists());
    assert!(read_conversion_journal(&state, "official").unwrap().is_none());
}

#[test]
fn a_conversion_interrupted_mid_move_is_finished_from_its_journal() {
    let (_holder, root, source, state) = conversion_fixture("crashed", "1.21.1");
    let name = "Crash Pack";
    let target = root.join("versions").join(name);
    write_conversion_profile(&state, &root, name);
    std::fs::create_dir_all(target.join("mods")).unwrap();
    std::fs::rename(source.join("mods/sodium.jar"), target.join("mods/sodium.jar")).unwrap();
    let journal = ConversionJournal {
        instance_id: "crashed".into(),
        source: source.to_string_lossy().into_owned(),
        target: target.to_string_lossy().into_owned(),
        name: name.into(),
        game_version: "1.21.1".into(),
        installed_id: "1.21.1".into(),
        loader: "vanilla".into(),
        loader_version: String::new(),
        phase: "moving".into(),
        backup_id: String::new(),
        game_folder: root.to_string_lossy().into_owned(),
        validated: true,
        profile_sha256: None,
    };
    write_conversion_journal(&state, &journal).unwrap();
    let recovered = recover_conversion_inner(&state, "crashed").unwrap();
    assert_eq!(recovered.kind, "version");
    assert!(!source.exists());
    assert!(target.join("mods/sodium.jar").is_file());
    assert!(target.join("saves/World/level.dat").is_file());
    assert!(read_conversion_journal(&state, "crashed").unwrap().is_none());
    // Replaying the same recovery is harmless after the record was switched.
    write_conversion_journal(&state, &journal).unwrap();
    let again = recover_conversion_inner(&state, "crashed").unwrap();
    assert_eq!((again.kind.as_str(), again.version_id.as_str()), ("version", name));
    assert!(read_conversion_journal(&state, "crashed").unwrap().is_none());
}

#[test]
fn conversion_refuses_folders_the_launcher_does_not_manage() {
    let (_holder, _root, _source, state) = conversion_fixture("external", "1.21.1");
    let external = _holder.path().join("external");
    std::fs::create_dir_all(&external).unwrap();
    state.update(|data| {
        data.instances[0].game_directory = external.to_string_lossy().into_owned();
        Ok(())
    }).unwrap();
    let error = convert_managed_instance_inner(&state, "external", None).unwrap_err();
    assert_eq!(error, crate::errors::INSTANCE_CONVERT_UNSUPPORTED);
    assert!(external.is_dir(), "the refused folder is untouched");
}

#[test]
fn a_loader_switch_rewrites_a_version_folder_instance_profile() {
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/conversion-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    for (id, metadata) in [
        ("1.21.1", json!({ "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main" })),
        ("fabric-loader-0.16.9-1.21.1", json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
        })),
    ] {
        let directory = root.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    fs::write(root.join("versions/1.21.1/1.21.1.jar"), b"jar").unwrap();
    let folder = root.join("versions/Survival");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("Survival.json"), json!({ "id": "Survival", "inheritsFrom": "1.21.1" }).to_string()).unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted {
            config,
            instances: vec![Instance {
                id: "vx-survival".into(),
                name: "Survival".into(),
                version_id: "Survival".into(),
                game_directory: folder.to_string_lossy().into_owned(),
                kind: "version".into(),
                game_folder: root.to_string_lossy().into_owned(),
                isolated: true,
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let (switched, _) = apply_instance_loader_update(
        &state,
        "vx-survival",
        "fabric-loader-0.16.9-1.21.1",
        "fabric",
        "0.16.9",
        &crate::loader_parents::LoaderParents::default(),
    )
    .unwrap();
    assert_eq!(switched.version_id, "Survival", "the folder name stays the instance id");
    assert_eq!(switched.loader, "fabric");
    let profile: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("Survival.json")).unwrap()).unwrap();
    assert_eq!(profile["id"], "Survival");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
    assert!(crate::instance_records::profile_is_owned(
        &state.snapshot().unwrap(),
        &folder.join("Survival.json")
    ));
}

#[test]
fn c17_a_loader_switch_cut_short_after_its_profile_write_is_recorded_at_the_next_start() {
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/conversion-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    for (id, metadata) in [
        ("1.21.1", json!({ "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main" })),
        ("fabric-loader-0.16.9-1.21.1", json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
        })),
    ] {
        let directory = root.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    let folder = root.join("versions/Survival");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("Survival.json"), json!({ "id": "Survival", "inheritsFrom": "1.21.1" }).to_string()).unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted {
            config,
            instances: vec![Instance {
                id: "vx-survival".into(),
                name: "Survival".into(),
                version_id: "Survival".into(),
                game_directory: folder.to_string_lossy().into_owned(),
                kind: "version".into(),
                game_folder: root.to_string_lossy().into_owned(),
                isolated: true,
                loader: "quilt".into(),
                loader_version: "0.26.0".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    // The launcher exits after the new profile is written, before the record.
    let switched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_instance_loader_update_using(
            &state, "vx-survival", "fabric-loader-0.16.9-1.21.1", "fabric", "0.16.9",
            &crate::loader_parents::LoaderParents::default(),
            || panic!("the launcher exited"),
        )
    }));
    assert!(switched.is_err());
    let profile: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("Survival.json")).unwrap()).unwrap();
    assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
    assert_eq!(state.snapshot().unwrap().instances[0].loader, "quilt");
    let mut data: Persisted = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
    let mut edited = data.clone();
    assert!(recover_loader_switches(&mut data));
    assert!(!recover_loader_switches(&mut data));
    let record = &data.instances[0];
    assert_eq!((record.loader.as_str(), record.loader_version.as_str()), ("fabric", "0.16.9"));
    assert!(profile_is_owned(&data, &folder.join("Survival.json")));
    fs::write(folder.join("Survival.json"), br#"{"id":"Survival","custom":true}"#).unwrap();
    recover_loader_switches(&mut edited);
    assert_eq!(edited.instances[0].loader, "quilt");
    assert!(!profile_is_owned(&edited, &folder.join("Survival.json")));
}

#[cfg(windows)]
#[test]
fn path_choice_change_treats_old_verbatim_spelling_as_unchanged() {
    let plain = r"C:\Program Files\Java\bin\javaw.exe";
    let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
    assert!(!path_choice_changed(Some(plain), verbatim));
    assert!(!path_choice_changed(Some(verbatim), plain));
    assert!(path_choice_changed(Some(plain), r"C:\Program Files\Java\bin\java.exe"));
    assert!(path_choice_changed(None, plain));
}

#[cfg(windows)]
#[test]
fn chosen_java_path_is_stored_without_verbatim_prefix() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let state = LauncherState::test_fixture(
        root.path().join("data"),
        Persisted::default(),
        crate::storage::test_client(),
    );
    let current = Instance {
        id: "prefixed-java".into(),
        name: "Prefixed".into(),
        kind: "managed".into(),
        ..Default::default()
    };
    register(&state, current.clone()).unwrap();
    let plain = r"C:\Program Files\Java\bin\javaw.exe";
    let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
    let saved = save_instance_changes(
        &state,
        &current,
        vec![("javaPath".into(), json!(verbatim))],
        None,
    )
    .unwrap();
    assert_eq!(saved.java_path.as_deref(), Some(plain));
    assert_eq!(
        state.snapshot().unwrap().instances[0].java_path.as_deref(),
        Some(plain)
    );
}

#[test]
fn update_instance_saves_java_response_in_display_form() {
    let (_, body) = include_str!("../instances.rs")
        .split_once("pub async fn update_instance(")
        .unwrap();
    let body = crate::storage::executable_source(body.split_once("\n}").unwrap().0);
    let java = body.find("grants.choose_or_confirm(PathUse::Java").expect("java choice");
    let locked = body.find("let _operation = state.operation.lock().await;").unwrap();
    let segment = &body[java..locked];
    assert!(segment.contains("display_profile_path"), "{segment}");
    assert!(!segment.contains("to_string_lossy"), "{segment}");
}

#[test]
fn scan_reconciliation_keeps_verified_vanilla_metadata_when_an_official_folder_was_replaced() {
    use sha1::Digest as _;
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/conversion-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let game = holder.path().join("game");
    let data = holder.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let official = serde_json::to_vec(&json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
    })).unwrap();
    let manifest = json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{
            "id": "1.21.1", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
            "sha1": format!("{:x}", sha1::Sha1::digest(&official)),
        }]
    });
    fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    let verified = data.join("verified-profiles/versions/1.21.1/1.21.1.json");
    fs::create_dir_all(verified.parent().unwrap()).unwrap();
    fs::write(&verified, &official).unwrap();
    let version = game.join("versions/1.21.1");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("1.21.1.json"), json!({
        "id": "1.21.1", "type": "custom", "clientVersion": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}],
        "arguments": {"game": ["--username", "${auth_player_name}"]}
    }).to_string()).unwrap();
    fs::write(version.join("1.21.1.jar"), b"jar").unwrap();
    let mut config = crate::models::Config {
        game_directory: game.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        data,
        Persisted {
            config,
            instances: vec![Instance {
                id: "vx-1-21-1".into(),
                name: "1.21.1".into(),
                version_id: "1.21.1".into(),
                game_directory: version.to_string_lossy().into_owned(),
                kind: "version".into(),
                game_folder: game.to_string_lossy().into_owned(),
                isolated: true,
                loader: "vanilla".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    let record = snapshot.instances.iter().find(|item| item.version_id == "1.21.1").unwrap();
    assert_eq!(record.loader, "vanilla");
    assert_eq!(record.issue, None);
}

#[test]
fn library_refresh_reads_each_version_profile_only_once() {
    use sha1::Digest as _;
    let holder = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/conversion-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let game = holder.path().join("game");
    let versions = game.join("versions");
    let data = holder.path().join("data");
    fs::create_dir_all(&versions).unwrap();
    fs::create_dir_all(&data).unwrap();
    let mut manifest_versions = Vec::new();
    let mut profile_paths = Vec::new();
    let mut instances = Vec::new();
    let mut add_profile = |id: &str, value: Value, manifest_type: Option<&str>, register: bool| {
        let folder = versions.join(id);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{id}.json"));
        let bytes = serde_json::to_vec(&value).unwrap();
        fs::write(&path, &bytes).unwrap();
        if manifest_type.is_some() {
            fs::write(folder.join(format!("{id}.jar")), b"jar").unwrap();
            manifest_versions.push(json!({
                "id": id,
                "type": manifest_type.unwrap(),
                "url": format!("https://piston-meta.mojang.com/v1/packages/{id}.json"),
                "sha1": format!("{:x}", sha1::Sha1::digest(&bytes)),
            }));
        }
        profile_paths.push(path);
        if register {
            instances.push(Instance {
                id: version_instance_id(&game.to_string_lossy(), id),
                name: id.into(),
                version_id: id.into(),
                game_directory: folder.to_string_lossy().into_owned(),
                kind: "version".into(),
                game_folder: game.to_string_lossy().into_owned(),
                isolated: true,
                loader: "vanilla".into(),
                ..Default::default()
            });
        }
    };
    for index in 1..=16 {
        let id = format!("1.20.{index}");
        add_profile(&id, json!({
            "id": id, "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        }), Some("release"), index <= 8);
    }
    let mut snapshots = Vec::new();
    for index in 1..=64 {
        let id = format!("24w{index:02}a");
        add_profile(&id, json!({
            "id": id, "type": "snapshot", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        }), Some("snapshot"), index <= 32);
        snapshots.push(id);
    }
    for index in 0..24 {
        let id = format!("Child{index:02}");
        let parent = &snapshots[index % snapshots.len()];
        add_profile(&id, json!({"id": id, "inheritsFrom": parent}), None, index < 12);
    }
    let manifest = json!({
        "latest": {"release": "1.20.16", "snapshot": "24w64a"},
        "versions": manifest_versions,
    });
    fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    let mut config = crate::models::Config {
        game_directory: game.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        data,
        Persisted {
            config,
            instances,
            ..Default::default()
        },
        crate::storage::test_client(),
    );

    crate::storage::reset_profile_reads();
    let started = std::time::Instant::now();
    let mut scan_reads = Vec::new();
    sync_version_instances_using(&state, || {
        scan_reads = crate::storage::take_profile_reads();
    })
    .unwrap();
    let first = started.elapsed();
    let update_reads = crate::storage::take_profile_reads();

    let mut steady = Vec::new();
    let mut steady_update_reads = 0;
    let mut steady_scan_reads = Vec::new();
    for _ in 0..5 {
        crate::storage::reset_profile_reads();
        let started = std::time::Instant::now();
        let mut reads = Vec::new();
        sync_version_instances_using(&state, || {
            reads = crate::storage::take_profile_reads();
        })
        .unwrap();
        steady.push(started.elapsed());
        steady_update_reads += crate::storage::take_profile_reads().len();
        steady_scan_reads = reads;
    }
    steady.sort();
    eprintln!(
        "library refresh: first={first:?} median={:?} scan_reads={} update_reads={} steady_update_reads={}",
        steady[steady.len() / 2],
        scan_reads.len(),
        update_reads.len(),
        steady_update_reads,
    );

    assert!(update_reads.is_empty(), "profiles reread inside state.update: {update_reads:?}");
    assert_eq!(steady_update_reads, 0);
    let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for path in scan_reads.iter().chain(update_reads.iter()) {
        *counts.entry(path.clone()).or_default() += 1;
    }
    let expected: std::collections::HashSet<_> = profile_paths.iter().cloned().collect();
    assert_eq!(counts.keys().cloned().collect::<std::collections::HashSet<_>>(), expected);
    for path in &profile_paths {
        let id = path.parent().unwrap().file_name().unwrap().to_string_lossy();
        if id.starts_with("1.20.") {
            let count = counts.get(path).copied().unwrap_or(0);
            assert_eq!(count, 1, "{} read {count} times", path.display());
        }
    }
    assert_eq!(steady_scan_reads.len(), scan_reads.len());
    let snapshot = state.snapshot().unwrap();
    for id in profile_paths.iter().filter_map(|path| path.parent().unwrap().file_name().map(|name| name.to_string_lossy().into_owned())) {
        let record = snapshot.instances.iter().find(|item| item.version_id == id).unwrap();
        assert_eq!(record.loader, "vanilla", "{id}");
        assert_eq!(record.issue, None, "{id}");
    }
}

/// One update of the mods folder in the instance's history, with a file it keeps.
fn put_update_history(game: &Path, status: &str) -> String {
    let mods = game.join("mods");
    fs::create_dir_all(&mods).unwrap();
    let id = Uuid::new_v4().to_string();
    let path = crate::resource_history::journal_path(&crate::resource_history::history_root(&mods).unwrap(), &id).unwrap();
    let kept = path.with_file_name("before");
    fs::create_dir_all(&kept).unwrap();
    fs::write(kept.join("old.jar"), b"a replaced mod").unwrap();
    crate::resource_history::save_journal(&path, &crate::resource_history::Journal {
        id: id.clone(),
        name: "Fixture".into(),
        created_at: "2026-12-24T12:00:00Z".into(),
        status: status.into(),
        directory: mods.to_string_lossy().into_owned(),
        projects: vec![],
        before_exists: true, returning_inventory: None,
        before: collect_files(&kept).unwrap(),
        after: vec![],
    })
    .unwrap();
    format!(".launcher-resource-history/mods/{id}")
}

#[test]
fn a_copy_of_an_instance_holds_no_finished_update_history() {
    with_instance_scratch(|state, instance, root| {
        let game = Path::new(&instance.game_directory);
        for status in ["committed", "failed", "recovered", "rolledBack"] {
            put_update_history(game, status);
        }
        let backup = backup_inner(state, instance).unwrap();
        assert_instance_archive_omits_runtime_scratch(Path::new(&backup.path));
        let output = root.join("personal.zip");
        export_zip_inner(state, &instance.id, output.to_str().unwrap()).unwrap();
        assert_instance_archive_omits_runtime_scratch(&output);
        let cloned = clone_inner(state, &instance.id, "Cloned instance").unwrap();
        assert!(!Path::new(&cloned.game_directory).join(".launcher-resource-history").exists());
    });
}

#[test]
fn a_backup_holds_an_interrupted_update_since_it_can_have_the_only_mods() {
    with_instance_scratch(|state, instance, _| {
        let game = Path::new(&instance.game_directory);
        put_update_history(game, "committed");
        let mut expected = Vec::new();
        for status in ["staged", "parking", "committing", "rollingBack", "recoveryRequired", "from a later version"] {
            let update = put_update_history(game, status);
            expected.extend([format!("{update}/before/old.jar"), format!("{update}/journal.json")]);
        }
        // The legacy marker of a rollback that did not end.
        let unfinished = put_update_history(game, "committed");
        fs::create_dir(game.join(&unfinished).join("rolled-forward")).unwrap();
        // Without a readable journal nobody can tell.
        let unreadable = put_update_history(game, "committed");
        fs::write(game.join(&unreadable).join("journal.json"), b"{").unwrap();
        let orphan = put_update_history(game, "committed");
        fs::remove_file(game.join(&orphan).join("journal.json")).unwrap();
        for update in [unfinished, unreadable] {
            expected.extend([format!("{update}/before/old.jar"), format!("{update}/journal.json")]);
        }
        expected.push(format!("{orphan}/before/old.jar"));
        expected.sort();
        let backup = backup_inner(state, instance).unwrap();
        let held: Vec<_> = read_backup(Path::new(&backup.path)).unwrap().files.into_iter()
            .map(|file| file.relative)
            .filter(|name| name.starts_with(".launcher-resource-history"))
            .collect();
        assert_eq!(held, expected);
    });
}

#[test]
fn a_restore_and_a_pack_update_keep_the_update_history_of_the_instance() {
    let (_fixture, live, registered, state) = c10_setup("kept-history");
    blocking(&runtime(), move || {
        let update = put_update_history(&live, "committed");
        let kept = live.join(&update).join("before/old.jar");
        let backup = backup_inner(&state, &registered).unwrap();
        fs::write(live.join("mods/a.jar"), b"edited").unwrap();
        let restored = restore_inner(&state, &registered.id, &backup.id).unwrap();
        assert_eq!(fs::read(live.join("mods/a.jar")).unwrap(), b"old jar");
        assert_eq!(fs::read(&kept).unwrap(), b"a replaced mod");
        let previous = PathBuf::from(restored.previous_directory.unwrap());
        assert!(previous.is_dir() && !previous.join(".launcher-resource-history").exists());

        let stage = stage_pack_update(&state, &registered, 0).unwrap();
        assert!(!stage.path().join(".launcher-resource-history").exists());
        let expected = c10_change_stage(stage.path());
        let done = commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
        assert_eq!(done.previous_directory, None);
        assert_eq!(fs::read(&kept).unwrap(), b"a replaced mod");
    });
}

/// A folder without a journal is what an update leaves that ended while it still copied. It goes
/// along, and must not keep the finished updates from it.
#[test]
fn a_pack_update_keeps_every_finished_update_beside_an_interrupted_one() {
    let (_fixture, live, registered, state) = c10_setup("mixed-history");
    blocking(&runtime(), move || {
        let update = put_update_history(&live, "committed");
        let orphan = put_update_history(&live, "committed");
        fs::remove_file(live.join(&orphan).join("journal.json")).unwrap();
        let stage = stage_pack_update(&state, &registered, 0).unwrap();
        let expected = c10_change_stage(stage.path());
        let done = commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
        assert_eq!(done.previous_directory, None);
        for kept in [update, orphan] {
            assert_eq!(fs::read(live.join(kept).join("before/old.jar")).unwrap(), b"a replaced mod");
        }
    });
}

#[cfg(windows)]
#[test]
fn an_old_folder_stays_while_it_holds_history_that_could_not_move() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_fixture, live, registered, state) = c10_setup("held-history");
    blocking(&runtime(), move || {
        let update = put_update_history(&live, "committed");
        let stage = stage_pack_update(&state, &registered, 0).unwrap();
        let expected = c10_change_stage(stage.path());
        let previous = stage.paths.previous.clone();
        let held = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (open, kept) = (held.clone(), previous.join(&update).join("before/old.jar"));
        // Another program opens a kept file right after the folders were swapped.
        crate::test_points::hook(&live, "carry-over", move || {
            *open.lock().unwrap() = Some(fs::OpenOptions::new().read(true).share_mode(1).open(&kept).unwrap());
        });
        let done = commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
        held.lock().unwrap().take().unwrap();
        assert_eq!(done.previous_directory.map(PathBuf::from).as_deref(), Some(previous.as_path()));
        assert_eq!(fs::read(previous.join(update).join("before/old.jar")).unwrap(), b"a replaced mod");
    });
}

/// Backups of earlier versions hold the history of their time. What came later is added to it.
#[test]
fn restoring_a_backup_with_history_keeps_the_later_updates_too() {
    let (_fixture, live, registered, state) = c10_setup("later-history");
    blocking(&runtime(), move || {
        let first = put_update_history(&live, "recoveryRequired");
        let backup = backup_inner(&state, &registered).unwrap();
        let second = put_update_history(&live, "committed");
        restore_inner(&state, &registered.id, &backup.id).unwrap();
        for kept in [first, second] {
            assert_eq!(fs::read(live.join(kept).join("before/old.jar")).unwrap(), b"a replaced mod");
        }
    });
}

#[test]
fn a_startup_cleanup_after_a_swap_brings_the_history_over() {
    let (_root, state, mut stage, _) = published_update();
    fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
    // The launcher ended after the swap, before it moved the history.
    let update = put_update_history(&stage.paths.previous, "committed");
    stage.staging.unlock();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!stage.paths.previous.exists());
    assert_eq!(fs::read(stage.paths.live.join(update).join("before/old.jar")).unwrap(), b"a replaced mod");
}

#[test]
fn an_interrupted_restore_accepts_a_backup_that_earlier_versions_wrote_with_the_history() {
    let root = fixture_folder("restore-history");
    let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
    place(&paths.previous, b"original");
    let update = put_update_history(&paths.previous, "committed");
    let original = collect_files(&paths.previous).unwrap();
    assert!(original.iter().any(|file| file.relative.starts_with(&update)));
    // Scratch of a game that ran was never part of such a backup.
    let scratch = paths.previous.join(format!(".launcher-temp/run-{}", Uuid::new_v4()));
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("launcher.args"), b"runtime").unwrap();
    let selected = place(&paths.stage, b"selected backup");
    let kept = paths.previous.join(&update).join("before/old.jar");
    fs::write(&kept, b"changed").unwrap();
    assert!(recover_layout(&paths, Some(&original), &selected).is_err());
    fs::write(&kept, b"a replaced mod").unwrap();
    recover_layout(&paths, Some(&original), &selected).unwrap();
    assert_eq!(fs::read(paths.live.join("fixture")).unwrap(), b"original");
}

#[test]
fn startup_cleanup_recognizes_a_copy_published_by_an_earlier_version_with_its_history() {
    let (_root, state, mut stage, intent) = published_update();
    fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
    put_update_history(&stage.paths.live, "committed");
    let files = collect_files(&stage.paths.live).unwrap();
    // The lock names the hash of every published file, then including the history.
    let published = crate::instance_restore::published_hash(stage.token, &intent.after, &files).unwrap();
    let lock = stage.staging.lock_file().unwrap();
    let mut written = Vec::new();
    std::io::Seek::rewind(lock).unwrap();
    lock.read_to_end(&mut written).unwrap();
    let (profile, saved) = written.split_at(stage_profile(&state).len());
    let mut saved: serde_json::Value = serde_json::from_slice(saved).unwrap();
    saved["published"] = published.into();
    lock.set_len(0).unwrap();
    std::io::Seek::rewind(lock).unwrap();
    lock.write_all(&[profile, saved.to_string().as_bytes()].concat()).unwrap();
    stage.staging.unlock();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!stage.paths.previous.exists());
}

#[test]
fn an_archive_stops_before_it_fills_the_drive() {
    let fixture = fixture_folder("archive-space");
    let source = fixture.path().join("source");
    fs::create_dir(&source).unwrap();
    // Content that does not get smaller.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let bytes: Vec<u8> = (0..5 * MIB / 8).flat_map(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed.to_le_bytes()
    }).collect();
    for name in ["a", "b", "c", "d"] {
        fs::write(source.join(name), &bytes).unwrap();
    }
    let files = collect_files(&source).unwrap();
    let output = fixture.path().join("backup.zip");
    let write = |files: &[FileRecord], free: Option<u64>| {
        let looks = std::cell::Cell::new(0);
        let result = write_archive_using(&source, &output, files, "launcher-backup.json", b"{}", None, &|folder| {
            assert_eq!(folder, fixture.path());
            looks.set(looks.get() + 1);
            free
        });
        (result, looks.get())
    };
    let error = write(&files, Some(10 * MIB)).0.unwrap_err();
    assert_eq!(backup_space_shortfall(&error), Some((85, 10)), "the files plus the reserve");
    let shown = crate::errors::expected(error);
    assert_eq!((shown.code.as_str(), &shown.params["available"]), ("backup.noSpace", &serde_json::json!(10)));
    assert_eq!(crate::parts::file_count(fixture.path()), 1, "only the source is left");
    // Room for the archive is enough, also when the files would not fit with the reserve.
    let (written, looks) = write(&files, Some(crate::disk_space::IMPORT_SPACE_RESERVE));
    written.unwrap();
    assert_eq!(looks, 2, "every 8 MB");
    fs::remove_file(&output).unwrap();
    // A small one is always tried, and a drive that does not say never refuses.
    for name in ["b", "c", "d"] {
        fs::remove_file(source.join(name)).unwrap();
    }
    write(&files[..1], Some(MIB)).0.unwrap();
    fs::remove_file(&output).unwrap();
    write(&files[..1], None).0.unwrap();
}

/// Copying an instance, isolating one and importing a server all go through this copy.
#[test]
fn a_copy_that_cannot_fit_is_refused_before_its_first_file() {
    let fixture = fixture_folder("copy-space");
    let (source, target) = (fixture.path().join("source"), fixture.path().join("target"));
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a"), b"a").unwrap();
    let mut files = collect_files(&source).unwrap();
    files.push(FileRecord { relative: "huge".into(), size: u64::MAX / 4, sha256: String::new() });
    let error = crate::file_inventory::copy_snapshot(&source, &target, &files).unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "launcherSource.noSpace");
    assert_eq!(crate::parts::file_count(&target), 0);
}

#[test]
fn a_pack_update_without_room_for_its_copy_leaves_nothing_behind() {
    let (_fixture, live, registered, state) = c10_setup("update-space");
    blocking(&runtime(), move || {
        let before = collect_files(&live).unwrap();
        // The copy itself, or the new files that go into it.
        for (added, free) in [(0, MIB), (1000 * MIB, 1000 * MIB)] {
            let error = stage_pack_update_using(&state, &registered, added, &|folder| {
                assert_eq!(folder, live.parent().unwrap());
                Some(free)
            }).err().unwrap();
            assert_eq!(error.code, "launcherSource.noSpace");
            assert_eq!(collect_files(&live).unwrap(), before);
            assert_eq!(fs::read_dir(live.parent().unwrap()).unwrap().count(), 1, "no copy");
            assert!(backup_files(&state, &registered.id).is_empty(), "no backup of an update that never began");
        }
        stage_pack_update_using(&state, &registered, 900 * MIB, &|_| Some(1000 * MIB)).unwrap();
    });
}

#[test]
fn aurora_vs01_copy_never_substitutes_the_active_folder_for_an_unavailable_owner() {
    let (holder, state, pack) = named_pack_fixture();
    write_version(Path::new(&pack.game_folder), &json!({"id": "1.21.1"}));
    let unavailable = holder.path().join("Aurora");
    fs::write(&unavailable, b"not a directory").unwrap();
    state.update(|data| {
        data.instances[0].game_folder = unavailable.display().to_string();
        data.instances[0].game_directory = unavailable.join("versions/Pack").display().to_string();
        Ok(())
    }).unwrap();
    let state = Arc::new(state);
    let result = runtime().block_on(crate::instance_creation::copy_instance_inner(
        &state, &pack.id, Some("AuroraCopy"),
    ));
    assert!(result.is_err());
    assert!(!holder.path().join("game/versions/AuroraCopy").exists());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn aurora_vs04_parked_mods_block_isolation_and_copy() {
    use crate::resource_history::{Journal, history_root, journal_path, save_journal};
    let (_holder, state, pack) = named_pack_fixture();
    write_version(Path::new(&pack.game_folder), &json!({"id": "1.21.1"}));
    let state = Arc::new(state);
    let mods = Path::new(&pack.game_directory).join("mods");
    let id = Uuid::new_v4().to_string();
    let path = journal_path(&history_root(&mods).unwrap(), &id).unwrap();
    let before = path.parent().unwrap().join("before");
    fs::create_dir_all(&before).unwrap();
    fs::write(before.join("Aurora.jar"), b"original").unwrap();
    save_journal(&path, &Journal {
        id, name: "Aurora".into(), status: "parking".into(),
        created_at: chrono::Utc::now().to_rfc3339(), directory: mods.display().to_string(),
        projects: vec!["Aurora".into()], before_exists: true, returning_inventory: None,
        before: collect_files(&before).unwrap(), after: vec![],
    }).unwrap();
    let pending = crate::errors::RESOURCE_RECOVERY_REQUIRED;
    assert_eq!(crate::resource_transactions::require_no_resource_transaction(mods.parent().unwrap()).unwrap_err(), pending);
    let isolation = crate::instance_isolation::set_instance_isolation_inner(&state, &pack.id, false, false);
    let copy = runtime().block_on(crate::instance_creation::copy_instance_inner(
        &state, &pack.id, Some("Aurora"),
    ));
    assert_eq!(isolation.unwrap_err(), pending);
    assert_eq!(copy.unwrap_err(), pending);
    assert!(!mods.exists());
}

#[test]
fn aurora_shared_history_recovers_only_the_registered_versions_parked_mods() {
    use crate::resource_request::ResourceKind;
    use crate::resource_updates::{history_for_target, recover_resource_update_inner};
    use crate::instance_isolation::set_instance_isolation_inner;
    let (_holder, state, pack) = named_pack_fixture();
    set_instance_isolation_inner(&state, &pack.id, false, false).unwrap();
    let shared = Path::new(&pack.game_folder).join("mods");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("Aurora.jar"), b"shared").unwrap();
    // An older launcher allowed switching to Shared while these files were parked.
    let mods = Path::new(&pack.game_directory).join("mods");
    let id = Uuid::new_v4().to_string();
    let path = crate::resource_history::journal_path(&crate::resource_history::history_root(&mods).unwrap(), &id).unwrap();
    let transaction = path.parent().unwrap();
    let before = transaction.join("before");
    fs::create_dir_all(&before).unwrap();
    fs::create_dir(transaction.join("next")).unwrap();
    fs::write(before.join("Aurora.jar"), b"original").unwrap();
    crate::resource_history::save_journal(&path, &crate::resource_history::Journal {
        id, name: "Aurora".into(), status: "parking".into(),
        created_at: chrono::Utc::now().to_rfc3339(), directory: mods.display().to_string(),
        projects: vec!["Aurora".into()], before_exists: true, returning_inventory: None,
        before: collect_files(&before).unwrap(), after: vec![],
    }).unwrap();
    let isolate = || set_instance_isolation_inner(&state, &pack.id, true, false);
    assert_eq!(isolate().unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
    let history = || history_for_target(&state, "Pack", Some(&pack.id), ResourceKind::Mod).unwrap();
    let rows = history();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].can_recover);
    let recover = |running: &[crate::running_games::RunningGame]| recover_resource_update_inner(
        &state, "Pack", Some(&pack.id), ResourceKind::Mod, &rows[0].update_id, running,
    );
    let game = crate::running_games::RunningGame {
        game_id: "Aurora".into(), pid: 7, version_id: "Aurora".into(), instance_id: None,
        game_directory: pack.game_directory.clone(), started_at: "now".into(),
        patched_lwjgl: None, library_root: String::new(),
    };
    assert_eq!(recover(&[game]).err().unwrap().code, "resource.recoveryRunning");
    assert!(!mods.exists());
    assert_eq!(recover(&[]).unwrap().status, "recovered");
    assert!(history().is_empty());
    assert_eq!(fs::read(shared.join("Aurora.jar")).unwrap(), b"shared");
    assert_eq!(fs::read(mods.join("Aurora.jar")).unwrap(), b"original");
    assert!(isolate().unwrap().isolated);
}

#[test]
fn aurora_vs02_parked_child_protects_its_parent() {
    let (_holder, state, pack) = named_pack_fixture();
    let live = Path::new(&pack.game_directory);
    for folder in ["mods", "config"] {
        fs::create_dir(live.join(folder)).unwrap();
    }
    fs::write(live.join("config/old.txt"), b"old").unwrap();
    fs::write(live.join("mods/a.jar"), b"old").unwrap();
    fs::write(live.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"Aurora"}"#).unwrap();
    let parent = live.with_file_name("Aurora");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("Aurora.json"), br#"{"id":"Aurora","inheritsFrom":"1.21.1"}"#).unwrap();
    let record = build_version_instance("Aurora", "Aurora", &parent, &pack.game_folder, "vanilla", "").unwrap();
    state.update(|data| { data.instances.push(record.clone()); Ok(()) }).unwrap();
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &pack);
        fs::rename(&pack.game_directory, &stage.paths.previous).unwrap();
        let profile = stage.paths.previous.join("Pack.json");
        drop(stage);
        fs::rename(&profile, profile.with_extension("saved")).unwrap();
        let blocked = crate::instance_removal::delete_instance_inner(&state, &record.id, true, true);
        assert_eq!(blocked.unwrap_err(), crate::errors::RESTORE_PENDING);
        fs::rename(profile.with_extension("saved"), &profile).unwrap();
        let result = crate::instance_removal::delete_instance_inner(&state, &record.id, true, true);
        assert!(result.unwrap_err().contains("Pack"));
        assert!(parent.is_dir());
        recover_restore_inner(&state, &pack.id).unwrap();
    });
}

#[test]
fn aurora_vs05_named_creation_leaves_no_failed_folder_and_scans_as_isolated() {
    let (_holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_folder);
    fs::create_dir_all(root.join("saves/Aurora")).unwrap();
    let write = |id, loader| crate::instance_profiles::write_instance_profile(
        &state, root, "Aurora", "1.21.1", id, loader,
    );
    assert!(write("Absent", "fabric").is_err());
    let directory = root.join("versions/Aurora");
    assert!(!directory.exists());
    write("1.21.1", "vanilla").unwrap();
    assert!(directory.join("mods").is_dir() && directory.join("saves").is_dir());
    sync_version_instances(&state).unwrap();
    let data = state.snapshot().unwrap();
    assert!(data.instances.iter().find(|item| item.version_id == "Aurora").unwrap().isolated);
}

#[test]
fn aurora_vs06_scan_retries_after_a_loader_switch() {
    let (_holder, state, pack) = named_pack_fixture();
    let profile = Path::new(&pack.game_directory).join("Pack.json");
    let vanilla = fs::read(&profile).unwrap();
    let base = write_version(Path::new(&pack.game_folder), &json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
    }));
    fs::write(base.join("1.21.1.jar"), b"client").unwrap();
    fs::write(&profile, br#"{"id":"Pack","inheritsFrom":"1.21.1","mainClass":"loader.Main","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}"#).unwrap();
    sync_version_instances(&state).unwrap();
    assert_eq!(current(&state, &pack.id).loader, "fabric");
    let mut switched = false;
    sync_version_instances_using(&state, || {
        if !switched {
            fs::write(&profile, &vanilla).unwrap();
            state.update(|data| {
                data.instances[0].loader = "vanilla".into();
                data.instances[0].loader_version.clear();
                Ok(())
            }).unwrap();
            switched = true;
        }
    }).unwrap();
    sync_version_instances(&state).unwrap();
    assert_eq!(current(&state, &pack.id).loader, "vanilla");
}

#[test]
fn aurora_vs07_open_version_requires_an_existing_directory() {
    let (_holder, state, pack) = named_pack_fixture();
    let lookup = || crate::game_folder_commands::registered_folder(&state, "version", Some("Pack"), None);
    assert!(lookup().unwrap().is_dir());
    let live = Path::new(&pack.game_directory);
    fs::rename(live, live.with_file_name("Aurora")).unwrap();
    assert!(lookup().is_err());
    assert!(!live.exists());
}

#[test]
fn aurora_vs08_restore_refuses_a_changed_inherited_loader() {
    let (_holder, root, _, state) = conversion_fixture("Aurora", "1.21.1");
    let parent = |build: &str| json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
        "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{build}") }]
    });
    write_version(&root, &parent("0.15.11"));
    let folder = write_version(&root, &json!({ "id": "Aurora", "inheritsFrom": "fabric-loader-0.16.9-1.21.1" }));
    let child = register(&state, build_version_instance(
        "Aurora", "Aurora", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
    ).unwrap()).unwrap();
    blocking(&runtime(), move || {
        let backup = loader_switch_backup(&state, &child, &|_| None).unwrap();
        write_version(&root, &parent("0.16.9"));
        sync_version_instances(&state).unwrap();
        assert_eq!(current(&state, &child.id).loader_version, "0.16.9");
        let result = restore_inner(&state, &child.id, &backup.id);
        assert_eq!(result.err().unwrap().code, "backup.loaderChanged");
        assert_eq!(current(&state, &child.id).loader_version, "0.16.9");
        write_version(&root, &parent("0.15.11"));
        restore_inner(&state, &child.id, &backup.id).unwrap();
    });
}

#[test]
fn aurora_vs09_retry_detects_a_world_that_changed_since_the_first_copy() {
    let (_holder, state, pack) = named_pack_fixture();
    let shared = Path::new(&pack.game_folder).join("saves/Aurora");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("level.dat"), b"old").unwrap();
    let isolated = Path::new(&pack.game_directory);
    crate::instance_isolation::set_instance_isolation_inner(&state, &pack.id, false, false).unwrap();
    crate::instance_isolation::copy_shared_worlds(Path::new(&pack.game_folder), isolated).unwrap();
    crate::instance_isolation::copy_shared_worlds(Path::new(&pack.game_folder), isolated).unwrap();
    fs::write(shared.join("level.dat"), b"new").unwrap();
    let result = crate::instance_isolation::set_instance_isolation_inner(&state, &pack.id, true, true);
    assert_eq!(crate::errors::expected(result.unwrap_err()).code, "instance.worldCopyConflict");
    assert!(!current(&state, &pack.id).isolated);
    assert_eq!(fs::read(isolated.join("saves/Aurora/level.dat")).unwrap(), b"old");
    assert_eq!(fs::read(shared.join("level.dat")).unwrap(), b"new");
}

#[test]
fn aurora_vs10_managed_clone_keeps_the_source_owner() {
    let holder = fixture_folder("Aurora");
    let owner = holder.path().join("other");
    let source = owner.join("instances/Aurora");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("options.txt"), b"Aurora").unwrap();
    let mut original = backup_manifest("Aurora", &source, vec![]).instance;
    original.game_folder = owner.display().to_string();
    let state = Arc::new(fixture_state(holder.path(), &original));
    let copy = runtime().block_on(crate::instance_creation::copy_instance_inner(
        &state, &original.id, Some("AuroraClone"),
    )).unwrap();
    assert_eq!(copy.game_folder, original.game_folder);
    assert!(owner.join("instances").join(copy.id).join("options.txt").is_file());
}

#[test]
fn aurora_vs12_refresh_bounds_cross_folder_probes() {
    let (holder, state, _) = named_pack_fixture();
    let other = holder.path().join("Aurora");
    for root in [holder.path().join("game"), other.clone()] {
        for index in 0..12 {
            write_version(&root, &json!({"id": format!("Aurora{index}"), "inheritsFrom": "1.21.1"}));
        }
    }
    state.update(|data| {
        data.config.normalize_game_folders();
        data.config.game_directory = other.display().to_string();
        data.config.normalize_game_folders();
        Ok(())
    }).unwrap();
    sync_version_instances(&state).unwrap();
    sync_version_instances_using(&state, || crate::models::FOLDER_PROBES.with(|count| count.set(0))).unwrap();
    let probes = crate::models::FOLDER_PROBES.with(|count| count.get());
    assert!(probes < 32, "{probes} cross-folder probes after scanning");
    assert_eq!(state.snapshot().unwrap().instances.len(), 25);
}

#[test]
fn aurora_vs13_cancel_a_version_copy_before_publication() {
    let (_holder, state, pack) = named_pack_fixture();
    write_version(Path::new(&pack.game_folder), &json!({"id": "1.21.1"}));
    let state = Arc::new(state);
    let worker = state.clone();
    let root = crate::storage::configured_game_root(Path::new(&pack.game_folder)).unwrap();
    crate::test_points::hook(&root.join("versions/Pack/Pack.json"), "entry", move || {
        if let Some(task) = worker.control.list().first() {
            worker.control.cancel(&task.id);
        }
    });
    let result = runtime().block_on(crate::instance_creation::copy_instance_inner(
        &state, &pack.id, Some("Aurora"),
    ));
    assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
    assert_eq!(state.control.list()[0].status, "cancelled");
    assert!(!root.join("versions/Aurora").exists());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn aurora_vs14_cancel_explicit_recovery_before_moving_files() {
    let (_holder, state, paths, intent, before, after) = backup_intent_after_crash("Aurora", true);
    let state = Arc::new(state);
    blocking(&runtime(), move || {
        let task = state.control.begin("restore", "test", "Aurora").unwrap();
        let worker = state.clone();
        let id = task.clone();
        crate::test_points::hook(&paths.live.join("fixture"), "entry", move || worker.control.cancel(&id));
        let result = recover_restore_inner(&state, &intent.before.id);
        assert!(result.is_err());
        assert_eq!(collect_files(&paths.live).unwrap(), after.files);
        assert_eq!(collect_files(&paths.previous).unwrap(), before.files);
        assert!(read_intent(&backup_folder(&state, "test").unwrap()).unwrap().is_some());
        state.control.finish(&task, Some(crate::downloads::CANCELLED));
        recover_restore_inner(&state, &intent.before.id).unwrap();
    });
}

#[test]
fn aurora_vs14_cancel_during_final_archive_inventory() {
    let holder = fixture_folder("Aurora");
    let source = holder.path().join("source");
    let files = place(&source, b"Aurora");
    let state = Arc::new(fixture_state(holder.path(), &Instance::default()));
    let output = holder.path().join("Aurora.zip");
    blocking(&runtime(), move || {
        let task = state.control.begin("backup", "test", "Aurora").unwrap();
        let worker = state.clone();
        crate::test_points::hook(&source.join("fixture"), "entry", move || worker.control.cancel(&task));
        let result = write_archive_controlled(&source, &output, &files, "manifest.json", b"{}", Some(&state));
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
        assert!(!output.exists());
    });
}

#[test]
fn aurora_vs15_startup_reclaims_only_owned_partial_archives() {
    let (_holder, state, pack) = named_pack_fixture();
    let folder = backup_folder(&state, &pack.id).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let id = Uuid::new_v4();
    let partial = folder.join(format!(".launcher-export-{id}.part"));
    let keep = [folder.join(format!("{id}.zip")), folder.join(".launcher-export-Aurora.part"),
        folder.join(format!(".launcher-export-{}.part", id.simple()))];
    fs::write(&partial, b"partial").unwrap();
    for path in &keep {
        fs::write(path, b"keep").unwrap();
    }
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    assert!(!partial.exists());
    assert!(keep.iter().all(|path| path.is_file()));
}

#[test]
fn aurora_vs16_cancel_pack_staging_discards_only_its_own_backup() {
    let (_holder, live, record, state) = c10_setup("Aurora");
    let state = Arc::new(state);
    blocking(&runtime(), move || {
        let kept = backup_inner(&state, &record).unwrap();
        let task = state.control.begin("modpack", "test", "Aurora").unwrap();
        let worker = state.clone();
        crate::test_points::hook(&live, "backup", move || worker.control.cancel(&task));
        let result = stage_pack_update(&state, &record, 0);
        assert!(result.is_err());
        assert_eq!(backup_files(&state, &record.id), [format!("{}.zip", kept.id)]);
    });
}

#[test]
fn aurora_vs11_refresh_finishes_only_a_confirmed_managed_deletion() {
    let (holder, live, record, state) = c10_setup("Aurora");
    let parent = live.parent().unwrap();
    state.update(|data| {
        data.instances[0].game_folder = data.config.game_directory.clone();
        data.instances.push(Instance {
            id: "Aurora".into(), name: "Aurora".into(), kind: "managed".into(),
            game_directory: parent.join("Aurora").display().to_string(),
            game_folder: data.config.game_directory.clone(), ..Default::default()
        });
        Ok(())
    }).unwrap();
    crate::test_points::hook(&live, "instance-removed", || panic!("interrupted before saving"));
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::instance_removal::delete_instance_inner(&state, &record.id, true, true)
    }));
    assert!(interrupted.is_err() && !live.exists());
    let saved: Persisted = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
    let data_dir = state.data_dir.clone();
    drop(state);
    let restart = |data| LauncherState::test_fixture(data_dir.clone(), data, crate::storage::test_client());
    let state = restart(saved.clone());
    let offline = holder.path().join("offline");
    fs::rename(parent, &offline).unwrap();
    sync_version_instances(&state).unwrap();
    assert_eq!(state.snapshot().unwrap().instances.len(), 2);
    fs::rename(&offline, parent).unwrap();
    sync_version_instances(&state).unwrap();
    let remaining = state.snapshot().unwrap().instances;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "Aurora");
    drop(state);

    // A replacement at the same path is never removed by recovery.
    fs::create_dir(&live).unwrap();
    let state = restart(saved);
    sync_version_instances(&state).unwrap();
    assert_eq!(state.snapshot().unwrap().instances.len(), 2);
    assert!(live.is_dir());
}

#[test]
fn aurora_review1_rejects_colliding_ids_before_saving_either_root() {
    let (holder, state, pack) = named_pack_fixture();
    let other = holder.path().join("Aurora");
    let second = write_version(&other, &json!({"id":"Pack","inheritsFrom":"1.21.1"}));
    state.update(|data| {
        data.instances.clear();
        data.config.game_folders.clear();
        data.config.game_directory.clone_from(&pack.game_folder);
        data.config.normalize_game_folders();
        data.config.game_directory = other.display().to_string();
        data.config.normalize_game_folders();
        assert_eq!(data.config.game_folder_roots().len(), 2);
        Ok(())
    }).unwrap();
    // Model the IDs of two case-distinct roots on a case-sensitive volume
    // while keeping two physically distinct directories on ordinary Windows.
    let alias = pack.game_folder.to_ascii_uppercase();
    assert_eq!(version_instance_id(&alias, "Pack"), pack.id);
    let scan = || crate::instance_scan::scan_folders_once(
        &state, &mut || {}, |_, name| version_instance_id(&alias, name),
    );
    assert!(scan().is_err());
    assert!(state.snapshot().unwrap().instances.is_empty());
    register_version_instance(&state, pack.clone()).unwrap();
    assert!(scan().is_err());
    let mut conflicting = build_version_instance(
        "Pack", "Pack", &second, &other.display().to_string(), "vanilla", "",
    ).unwrap();
    conflicting.id.clone_from(&pack.id);
    assert!(register_version_instance(&state, conflicting.clone()).is_err());
    assert_eq!(current(&state, &pack.id).game_folder, pack.game_folder);
    state.update(|data| { data.instances.push(conflicting); Ok(()) }).unwrap();
    assert!(crate::instance_removal::delete_instance_inner(&state, &pack.id, true, true).is_err());
    assert_eq!(state.snapshot().unwrap().instances.len(), 2);
    assert!(second.join("Pack.json").exists());
    assert!(Path::new(&pack.game_directory).join("Pack.json").exists());
}

#[test]
fn aurora_review2_recreated_name_survives_restart_as_isolated() {
    aurora_interrupted_recreation(false);
}

#[test]
fn aurora_interrupted_create_replaces_the_isolated_registration() {
    aurora_interrupted_recreation(true);
}

fn aurora_interrupted_recreation(isolated: bool) {
    let (_holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_folder);
    fs::create_dir_all(root.join("saves/Aurora")).unwrap();
    if !isolated {
        crate::instance_isolation::set_instance_isolation_inner(&state, &pack.id, false, false).unwrap();
    }
    fs::rename(&pack.game_directory, root.join("removed")).unwrap();
    sync_version_instances(&state).unwrap();
    assert!(current(&state, &pack.id).folder_missing_since.is_some());
    crate::instance_profiles::write_instance_profile(&state, root, "Pack", "1.21.1", "1.21.1", "vanilla").unwrap();
    // The launcher exits before registration.
    let data_dir = state.data_dir.clone();
    let saved = serde_json::from_slice(&fs::read(data_dir.join("state.json")).unwrap()).unwrap();
    drop(state);
    let state = LauncherState::test_fixture(data_dir, saved, crate::storage::test_client());
    sync_version_instances(&state).unwrap();
    let recovered = current(&state, &pack.id);
    assert!(recovered.isolated);
    assert_ne!(recovered.created_at, pack.created_at);
    assert_eq!(Path::new(&recovered.game_directory), Path::new(&pack.game_directory));
    crate::instance_isolation::set_instance_isolation_inner(&state, &pack.id, false, false).unwrap();
    sync_version_instances(&state).unwrap();
    assert!(!current(&state, &pack.id).isolated);
}

#[test]
fn aurora_review3_parked_child_protects_unicode_parent_alias() {
    let (_holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_folder);
    let parent = write_version(root, &json!({"id":"Äther", "inheritsFrom":"1.21.1"}));
    let alias = if parent.with_file_name("äther").is_dir() { "äther" } else { "Äther" };
    write_version(root, &json!({"id":"Pack", "inheritsFrom":alias}));
    let record = build_version_instance("Äther", "Äther", &parent, &pack.game_folder, "vanilla", "").unwrap();
    register_version_instance(&state, record.clone()).unwrap();
    let live = Path::new(&pack.game_directory);
    for file in ["mods/a.jar", "config/old.txt"] {
        fs::create_dir_all(live.join(file).parent().unwrap()).unwrap();
        fs::write(live.join(file), b"old").unwrap();
    }
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &pack);
        fs::rename(&pack.game_directory, &stage.paths.previous).unwrap();
        drop(stage);
        let result = crate::instance_removal::delete_instance_inner(&state, &record.id, true, true);
        assert!(result.unwrap_err().contains("Pack"));
        assert!(parent.is_dir());
        recover_restore_inner(&state, &pack.id).unwrap();
    });
}

#[test]
fn aurora_review4_recorded_build_does_not_supply_an_inherited_library() {
    let (_holder, root, _, state) = conversion_fixture("Aurora", "1.21.1");
    let parent = |build: &str| json!({
        "id":"AuroraParent", "inheritsFrom":"1.21.1", "mainClass":"loader.Main",
        "libraries":[{"name":format!("net.fabricmc:fabric-loader:{build}")}]
    });
    write_version(&root, &parent("0.15.11"));
    let mut profile = json!({"id":"Aurora", "inheritsFrom":"AuroraParent",
        "launcherMetadata":{"loader":"fabric","loaderVersion":"0.15.11"}});
    let folder = write_version(&root, &profile);
    let child = register(&state, build_version_instance(
        "Aurora", "Aurora", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
    ).unwrap()).unwrap();
    blocking(&runtime(), move || {
        let backup = loader_switch_backup(&state, &child, &|_| None).unwrap();
        profile["libraries"] = parent("0.15.11")["libraries"].clone();
        write_version(&root, &profile);
        let embedded = loader_switch_backup(&state, &child, &|_| None).unwrap();
        write_version(&root, &parent("0.16.9"));
        assert_eq!(restore_inner(&state, &child.id, &backup.id).err().unwrap().code, "backup.loaderChanged");
        restore_inner(&state, &child.id, &embedded.id).unwrap();
    });
}

#[test]
fn refresh_finishes_an_interrupted_loader_switch_after_reconnect() {
    let (holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_folder);
    write_version(root, &json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}));
    let parents = crate::loader_parents::LoaderParents::before_active_install(&state);
    write_version(root, &json!({"id":"AuroraFabric","inheritsFrom":"1.21.1","mainClass":"loader.Main",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}));
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _operation = state.operation.try_lock().unwrap();
        apply_instance_loader_update_using(
            &state, &pack.id, "AuroraFabric", "fabric", "0.16.9", &parents,
            || panic!("exit after profile publication"),
        )
    }));
    assert!(interrupted.is_err());
    let profile = root.join("versions/Pack/Pack.json");
    let replacement = fs::read(&profile).unwrap();
    let data_dir = state.data_dir.clone();
    drop(state);

    // The profile is still on the absent drive when startup tries recovery.
    let offline = holder.path().join("offline");
    fs::rename(root, &offline).unwrap();
    let saved = data_dir.join("state.json");
    let mut data: Persisted = serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
    assert!(!recover_loader_switches(&mut data));
    let state = LauncherState::test_fixture(data_dir, data, crate::storage::test_client());
    sync_version_instances(&state).unwrap();
    assert!(state.snapshot().unwrap().pending_loader_switches.contains_key(&pack.id));
    assert_eq!(current(&state, &pack.id).loader, "vanilla");

    fs::rename(&offline, root).unwrap();
    sync_version_instances(&state).unwrap();
    let updated = current(&state, &pack.id);
    assert_eq!((updated.loader.as_str(), updated.loader_version.as_str()), ("fabric", "0.16.9"));
    assert_eq!(updated.derived_from.as_deref(), Some("AuroraFabric"));
    let bytes = fs::read(&saved).unwrap();
    let data: Persisted = serde_json::from_slice(&bytes).unwrap();
    assert!(data.pending_loader_switches.is_empty());
    assert!(profile_is_owned(&data, &profile));
    assert!(data.instances.iter().any(|item| item.version_id == "AuroraFabric" && item.hidden));
    sync_version_instances(&state).unwrap();
    assert_eq!(fs::read(&saved).unwrap(), bytes);
    assert_eq!(fs::read(profile).unwrap(), replacement);
}

#[test]
fn aurora_review5_scan_during_failed_loader_commit_preserves_vanilla() {
    let (_holder, state, pack) = named_pack_fixture();
    let root = Path::new(&pack.game_folder);
    write_version(root, &json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}));
    write_version(root, &json!({"id":"AuroraFabric","inheritsFrom":"1.21.1","mainClass":"loader.Main",
        "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}));
    let path = root.join("versions/Pack/Pack.json");
    let original = fs::read(&path).unwrap();
    // All loader switch entry points hold this lock through commit or rollback.
    let operation = state.operation.try_lock().unwrap();
    let result = apply_instance_loader_update_using(
        &state, &pack.id, "AuroraFabric", "fabric", "0.16.9",
        &crate::loader_parents::LoaderParents::default(), || {
            assert!(state.snapshot().unwrap().pending_loader_switches.contains_key(&pack.id));
            sync_version_instances(&state).unwrap();
            assert!(state.snapshot().unwrap().pending_loader_switches.contains_key(&pack.id));
            assert_eq!(current(&state, &pack.id).loader, "vanilla");
            state.set_closing(true);
        },
    );
    assert_eq!(result.unwrap_err(), "Launcher is closing");
    state.set_closing(false);
    assert_eq!(fs::read(path).unwrap(), original);
    drop(operation);
    sync_version_instances(&state).unwrap();
    assert!(state.snapshot().unwrap().pending_loader_switches.is_empty());
    assert_eq!(current(&state, &pack.id).loader, "vanilla");
}

#[test]
fn aurora_review6_installer_preserves_a_parked_childs_loader_parent() {
    let (_holder, state, pack) = named_pack_fixture();
    let root = PathBuf::from(&pack.game_folder);
    let profile = |build: &str| json!({
        "id":"AuroraParent", "inheritsFrom":"1.21.1", "mainClass":"loader.Main",
        "launcherMetadata":{"loader":"fabric","loaderVersion":build},
        "libraries":[{"name":format!("net.fabricmc:fabric-loader:{build}")}]
    });
    let parent = write_version(&root, &profile("0.15.11")).join("AuroraParent.json");
    let original = fs::read(&parent).unwrap();
    write_version(&root, &json!({"id":"AuroraMiddle", "inheritsFrom":"AuroraParent"}));
    write_version(&root, &json!({"id":"Pack", "inheritsFrom":"AuroraMiddle"}));
    let live = Path::new(&pack.game_directory);
    for file in ["mods/a.jar", "config/old.txt"] {
        fs::create_dir_all(live.join(file).parent().unwrap()).unwrap();
        fs::write(live.join(file), b"old").unwrap();
    }
    blocking(&runtime(), move || {
        let (stage, _) = c10_prepare_intent(&state, &pack);
        fs::rename(&pack.game_directory, &stage.paths.previous).unwrap();
        drop(stage);
        let install = |build| crate::loader_profiles::write_profile(&state, &root, &profile(build));
        install("0.15.11").unwrap();
        assert_eq!(install("0.16.9").unwrap_err(), crate::errors::RESTORE_PENDING);
        assert_eq!(fs::read(&parent).unwrap(), original);
        recover_restore_inner(&state, &pack.id).unwrap();
        install("0.16.9").unwrap();
    });
}

#[test]
fn aurora_review7_cancel_after_copy_verification_prevents_publication() {
    let (_holder, state, pack) = named_pack_fixture();
    write_version(Path::new(&pack.game_folder), &json!({"id":"1.21.1"}));
    let state = Arc::new(state);
    let worker = state.clone();
    let root = crate::storage::configured_game_root(Path::new(&pack.game_folder)).unwrap();
    let destination = root.join("versions/Aurora");
    crate::test_points::hook(&destination, "copy-publish", move || {
        worker.control.cancel(&worker.control.list()[0].id);
    });
    let result = runtime().block_on(crate::instance_creation::copy_instance_inner(
        &state, &pack.id, Some("Aurora"),
    ));
    assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
    assert!(!destination.exists());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn aurora_review7_cancel_after_archive_verification_prevents_publication() {
    let holder = fixture_folder("Aurora");
    let source = holder.path().join("source");
    let files = place(&source, b"Aurora");
    let state = Arc::new(fixture_state(holder.path(), &Instance::default()));
    let output = holder.path().join("Aurora.zip");
    blocking(&runtime(), move || {
        let task = state.control.begin("backup", "test", "Aurora").unwrap();
        let worker = state.clone();
        crate::test_points::hook(&output, "archive-publish", move || worker.control.cancel(&task));
        let result = write_archive_controlled(&source, &output, &files, "manifest.json", b"{}", Some(&state));
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
        assert!(!output.exists());
    });
}

#[test]
fn aurora_review7_cancel_after_first_hash_chunk_stops_before_the_second() {
    let holder = fixture_folder("Aurora");
    let path = holder.path().join("Aurora.bin");
    fs::write(&path, vec![42; 512 * 1024]).unwrap();
    let state = Arc::new(fixture_state(holder.path(), &Instance::default()));
    blocking(&runtime(), move || {
        let task = state.control.begin("backup", "test", "Aurora").unwrap();
        let worker = state.clone();
        let again = path.clone();
        crate::test_points::hook(&path, "sha256-chunk", move || {
            worker.control.cancel(&task);
            crate::test_points::hook(&again, "sha256-chunk", || panic!("hashed another chunk"));
        });
        let result = crate::storage::sha256_controlled(&path, &state.control.blocking_checkpoint());
        crate::test_points::HOOKS.lock().unwrap().retain(|(file, _, _)| file != &path);
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
    });
}

#[test]
fn aurora_review_conversion_follows_moved_evidence() {
    for recover in [false, true] {
        let (_holder, root, source, state) = conversion_fixture("aurora", "1.21.1");
        let target = root.join("versions/Aurora");
        state.update(|data| {
            data.instances[0].last_played = Some((chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339());
            data.session_files.entry("aurora".into()).or_default().directory = Some(source.display().to_string());
            Ok(())
        }).unwrap();
        fs::create_dir_all(source.join("logs")).unwrap();
        fs::create_dir_all(source.join("crash-reports")).unwrap();
        fs::write(source.join("logs/latest.log"), "Aurora log").unwrap();
        fs::write(source.join("crash-reports/report.txt"), "Aurora crash").unwrap();
        let state = Arc::new(state);
        let worker = state.clone();
        if recover {
            crate::instance_profiles::write_instance_profile(&state, &root, "Aurora", "1.21.1", "1.21.1", "vanilla").unwrap();
            fs::rename(source.join("logs"), target.join("logs")).unwrap();
            let mut journal = conversion_journal("aurora", &source, &target, "Aurora", "moving");
            journal.validated = true;
            write_conversion_journal(&state, &journal).unwrap();
            blocking(&runtime(), move || recover_conversion_inner(&worker, "aurora")).unwrap();
        } else {
            blocking(&runtime(), move || convert_managed_instance_inner(&worker, "aurora", Some("Aurora"))).unwrap();
        }
        let log = crate::processes::read_game_log_inner(&state, "Aurora", Some("aurora")).unwrap();
        let diagnosis = crate::processes::diagnose_instance_inner(&state, "Aurora".into(), Some("aurora".into())).unwrap();
        assert!(log.path.is_some(), "lost converted log, recovery={recover}");
        assert!(diagnosis.excerpt.contains("Aurora crash"));
    }
}
