use super::*;
use crate::file_inventory::collect_files;
use crate::staging::StagingDirectory;
use crate::storage::publish_archive_file;
use crate::file_inventory::collect_instance_files_controlled;
use crate::resource_transactions::{history, require_launch_ready, require_no_pending};

struct Aurora {
    _root: StagingDirectory,
    game: PathBuf,
    transaction: PathBuf,
    batch: Batch,
}

impl Aurora {
    fn new() -> Self {
        let root = StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/Aurora").join(uuid::Uuid::new_v4().to_string())).unwrap();
        let game = root.path().join("game");
        let id = uuid::Uuid::new_v4().to_string();
        let transaction = batch_root(&game).unwrap().join(&id);
        let work = transaction.join("work");
        let mut batch = Batch::new(id);
        for (folder, old, new, name) in [
            ("mods", "Aurora.jar", "Aurora.jar", "Aurora"),
            ("resourcepacks", "Night.zip", "Sky.zip", "Night"),
        ] {
            fs::create_dir_all(game.join(folder)).unwrap();
            fs::create_dir_all(work.join(folder)).unwrap();
            fs::write(game.join(folder).join(old), name).unwrap();
            fs::write(work.join(folder).join(new), format!("New {name}")).unwrap();
            for parent in [&game, &work] {
                fs::write(parent.join(folder).join("keep.txt"), b"kept").unwrap();
            }
            let before = collect_files(&game.join(folder)).unwrap();
            let after = collect_files(&work.join(folder)).unwrap();
            batch.record(folder, old, name, vec![name.into()], Default::default(), vec![], &before, &after).unwrap();
        }
        batch.prepare(&transaction, &|| Ok(())).unwrap();
        Self { _root: root, game, transaction, batch }
    }

    fn publish(&mut self) {
        self.batch.publish(&self.game, &self.transaction, require_no_pending, &|| Ok(()), || Ok(())).unwrap();
    }

    fn check(&self, updated: bool) {
        assert_eq!(fs::read_to_string(self.game.join("mods/Aurora.jar")).unwrap(), if updated { "New Aurora" } else { "Aurora" });
        assert_eq!(self.game.join("resourcepacks/Sky.zip").exists(), updated);
        assert_eq!(self.game.join("resourcepacks/Night.zip").exists(), !updated);
        require_launch_ready(&self.game).unwrap();
    }
}

#[test]
fn aurora_mixed_folders_share_one_size_one_clear_and_one_undo() {
    let mut fixture = Aurora::new();
    fixture.publish();
    fixture.check(true);
    let game = &fixture.game;
    let rows = history(&game.join("mods")).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(history(&game.join("resourcepacks")).unwrap().is_empty());
    assert_eq!(rows[0].size_bytes, super::super::folder_size(&fixture.transaction));
    assert!(rows[0].size_bytes > 0);
    let retained = collect_files(&fixture.transaction).unwrap();
    assert_eq!(retained.iter().filter(|file| file.relative.starts_with("before/")).count(), 2);
    assert!(!retained.iter().any(|file| file.relative.contains("keep.txt")));
    assert!(collect_instance_files_controlled(game, None).unwrap().iter().all(|file| !file.relative.contains(RESOURCE_HISTORY)));
    assert_eq!(rollback(game, &fixture.batch.id, Some(0)).unwrap().restored_files(), 1);
    assert_eq!(fs::read(game.join("mods/Aurora.jar")).unwrap(), b"Aurora");
    assert!(game.join("resourcepacks/Sky.zip").exists());
    assert!(rollback(game, &fixture.batch.id, Some(0)).is_err());
    assert_eq!(rollback(game, &fixture.batch.id, None).unwrap().restored_files(), 1);
    fixture.check(false);
    let cleared = super::super::clear(&game.join("mods")).unwrap();
    assert_eq!(cleared.removed, 1);
    assert!(cleared.freed_bytes > 0);
    assert!(history(&game.join("mods")).unwrap().is_empty());
}

#[test]
fn aurora_conflicts_name_every_changed_item_before_any_move() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let game = &fixture.game;
    fs::write(game.join("resourcepacks/Sky.zip"), b"edited").unwrap();
    fs::write(game.join("mods/New.jar"), b"added").unwrap();
    let error = rollback(game, &fixture.batch.id, None).err().unwrap();
    let names = error.params["names"].as_str().unwrap();
    for name in ["Night", "Sky.zip", "New.jar"] {
        assert!(names.contains(name), "{names}");
    }
    assert_eq!(fs::read(game.join("mods/Aurora.jar")).unwrap(), b"New Aurora");
    assert_eq!(fs::read(game.join("resourcepacks/Sky.zip")).unwrap(), b"edited");
    fs::remove_file(game.join("mods/New.jar")).unwrap();
    fs::write(game.join("resourcepacks/Sky.zip"), b"New Night").unwrap();
    fs::write(fixture.transaction.join("before/resourcepacks/Night.zip"), b"wrong").unwrap();
    assert!(rollback(game, &fixture.batch.id, None).is_err());
    fixture.check(true);
}

#[test]
fn aurora_every_interrupted_move_recovers_and_cannot_be_cleared_or_skipped_in_a_backup() {
    for undo in [false, true] {
        for stop in 0..=4 {
            let mut fixture = Aurora::new();
            if undo { fixture.publish(); }
            let game = &fixture.game;
            let transaction = &fixture.transaction;
            let mut moves = 0;
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fixture.batch.apply(game, transaction, None, require_no_pending, &|| Ok(()), || Ok(()), |source, target| {
                    if stop == 0 { panic!("Aurora before the first move"); }
                    publish_archive_file(source, target)?;
                    moves += 1;
                    if moves == stop { panic!("Aurora power loss"); }
                    Ok(())
                }).unwrap();
            }));
            assert!(stopped.is_err());
            assert_eq!(moves, stop);
            assert!(crate::resource_transactions::legacy_launch_ready(game).is_err(), "beta.7 after move {stop}, undo={undo}");
            assert!(require_launch_ready(game).is_err());
            assert!(collect_instance_files_controlled(game, None).unwrap().iter().any(|file| file.relative.ends_with("journal.json")));
            assert_eq!(super::super::clear(&game.join("mods")).unwrap().removed, 0);
            let recovered = recover(game, &fixture.batch.id).unwrap();
            assert_eq!(recovered.restored_files(), stop.min(2));
            fixture.check(undo);
            crate::resource_transactions::legacy_launch_ready(game).unwrap();
            if undo {
                rollback(game, &fixture.batch.id, None).unwrap();
                fixture.check(false);
            }
        }
    }
}

#[test]
fn aurora_failed_undo_reverses_completed_moves_without_losing_the_entry() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let mut calls = 0;
    let result = fixture.batch.apply(&fixture.game, &fixture.transaction, None, require_no_pending, &|| Ok(()), || Ok(()), |from, to| {
        calls += 1;
        if calls == 4 { return Err(io::ErrorKind::PermissionDenied.into()); }
        publish_archive_file(from, to)
    });
    assert_eq!(result.unwrap_err().code, "resource.unavailable");
    fixture.check(true);
    rollback(&fixture.game, &fixture.batch.id, None).unwrap();
    fixture.check(false);
}

#[test]
fn aurora_recovery_keeps_a_later_edit_and_retries_after_it_is_moved() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let game = &fixture.game;
    let id = &fixture.batch.id;
    let transaction = &fixture.transaction;
    fixture.batch.status = "rollingBack".into();
    fixture.batch.save(transaction).unwrap();
    let live = game.join("mods/Aurora.jar");
    let saved = transaction.join("after/mods/Aurora.jar");
    publish_archive_file(&live, &saved).unwrap();
    fs::write(&live, b"later").unwrap();
    assert_eq!(recover(game, id).err().unwrap().code, crate::errors::RESOURCE_RECOVERY_INCOMPLETE);
    assert_eq!(fs::read(&live).unwrap(), b"later");
    assert_eq!(fs::read(&saved).unwrap(), b"New Aurora");
    assert!(require_launch_ready(game).is_err());
    fs::rename(&live, game.join("later.jar")).unwrap();
    recover(game, id).unwrap();
    fixture.check(true);
}

#[test]
fn aurora_moving_an_instance_preserves_batch_undo_without_exposing_fragments_to_older_launchers() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let previous = &fixture.game;
    let live = previous.with_file_name("Aurora-copy");
    let files = collect_instance_files_controlled(previous, None).unwrap();
    fs::create_dir(&live).unwrap();
    crate::file_inventory::copy_into_owned_directory(previous, &live, &files).unwrap();
    assert!(super::super::carry_over(previous, &live));
    let rows = history(&live.join("mods")).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!super::super::history_root(&live.join("mods")).unwrap().exists(),
        "an older launcher sees no individual journal it could trim or undo");
    rollback(&live, &fixture.batch.id, None).unwrap();
    assert_eq!(fs::read(live.join("mods/Aurora.jar")).unwrap(), b"Aurora");
    assert_eq!(fs::read(live.join("resourcepacks/Night.zip")).unwrap(), b"Night");
}

#[test]
fn aurora_a_shared_dependency_blocks_only_the_item_that_supplied_it() {
    let mut fixture = Aurora::new();
    fixture.batch.items[0].kept.insert("mods/Shared.jar".into());
    fixture.batch.items[1].kept.insert("mods/Shared.jar".into());
    fixture.batch.refresh_links();
    assert!(fixture.batch.items.iter().all(|item| !item.shared));
    fixture.batch.items[1].kept.insert("mods/Aurora.jar".into());
    fixture.batch.refresh_links();
    fixture.publish();
    let id = &fixture.batch.id;
    assert!(rollback(&fixture.game, id, Some(0)).is_err());
    fixture.check(true);
    rollback(&fixture.game, id, Some(1)).unwrap();
    rollback(&fixture.game, id, Some(0)).unwrap();
    fixture.check(false);
}

#[test]
fn aurora_startup_reverses_an_interrupted_single_undo_only_after_the_writer_exits() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let game = &fixture.game;
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = game.to_string_lossy().into_owned();
    let state = crate::state::LauncherState::test_fixture(fixture._root.path().join("data"), data, crate::storage::test_client());
    fixture.batch.status = "rollingBack".into();
    fixture.batch.selected = Some(0);
    fixture.batch.save(&fixture.transaction).unwrap();
    let live = game.join("mods/Aurora.jar");
    publish_archive_file(&live, &fixture.transaction.join("after/mods/Aurora.jar")).unwrap();
    let held = hold(&batch_root(game).unwrap()).unwrap();
    crate::resource_deletion::recover_interrupted_deletions(&state);
    assert!(!live.exists());
    drop(held);
    crate::resource_deletion::recover_interrupted_deletions(&state);
    fixture.check(true);
    rollback(game, &fixture.batch.id, None).unwrap();
    fixture.check(false);
}

#[test]
fn aurora_a_stop_before_commit_discards_the_stage_without_a_phantom_update() {
    let fixture = Aurora::new();
    fixture.batch.save(&fixture.transaction).unwrap();
    recover(&fixture.game, &fixture.batch.id).unwrap();
    fixture.check(false);
    assert!(history(&fixture.game.join("mods")).unwrap().is_empty());
}

#[test]
fn aurora_review_late_edit_is_preserved_while_earlier_moves_are_reversed() {
    for undo in [false, true] {
        let mut fixture = Aurora::new();
        if undo { fixture.publish(); }
        let edit = fixture.game.join(if undo { "resourcepacks/Sky.zip" } else { "resourcepacks/Night.zip" });
        let mut count = 0;
        let error = fixture.batch.apply(&fixture.game, &fixture.transaction, None, require_no_pending, &|| Ok(()), || Ok(()), |from, to| {
            publish_archive_file(from, to)?;
            count += 1;
            if count == 1 { fs::write(&edit, b"player")?; }
            Ok(())
        }).unwrap_err();
        assert_eq!(error.code, "resource.batchConflict");
        assert_eq!(fs::read(&edit).unwrap(), b"player");
        fixture.check(undo);
    }
}

#[test]
fn aurora_review_bad_record_does_not_hide_another_batch() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let broken = batch_root(&fixture.game).unwrap().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&broken).unwrap();
    fs::write(broken.join("journal.json"), b"{").unwrap();
    let rows = history(&fixture.game.join("mods")).unwrap();
    assert!(rows.iter().any(|row| row.status == "committed"));
    assert!(rows.iter().any(|row| row.status == "unreadable"));
    assert!(require_launch_ready(&fixture.game).is_err());
}

#[test]
fn aurora_review_restore_interrupted_batch_from_zip_without_empty_folders() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let _enter = rt.enter();
    for (undo, stop) in [false, true].into_iter().flat_map(|undo| (1..=4).map(move |step| (undo, step))) {
        let mut fixture = Aurora::new();
        let instance = crate::state::SameRootFixture::new();
        let game = &instance.game;
        for folder in ["mods", "resourcepacks"] {
            fs::remove_file(fixture.game.join(folder).join("keep.txt")).unwrap();
            let state = fixture.batch.folders.get_mut(folder).unwrap();
            state.before.retain(|file| file.relative != "keep.txt");
            state.after.retain(|file| file.relative != "keep.txt");
        }
        for dir in ["mods", "resourcepacks", RESOURCE_HISTORY] {
            fs::rename(fixture.game.join(dir), game.join(dir)).unwrap();
        }
        let transaction = batch_root(game).unwrap().join(&fixture.batch.id);
        if undo { fixture.batch.publish(game, &transaction, require_no_pending, &|| Ok(()), || Ok(())).unwrap(); }
        let mut moved = 0;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fixture.batch.apply(game, &transaction, None, require_no_pending, &|| Ok(()), || Ok(()), |source, target| {
                publish_archive_file(source, target)?;
                moved += 1;
                if moved == stop { panic!("Aurora interrupted"); }
                Ok(())
            }).unwrap();
        }));
        assert_eq!(moved, stop);
        let archive = crate::instance_backups::backup_inner(&instance.state, &instance.instance).unwrap();
        crate::instance_restore::restore_inner(&instance.state, &instance.instance.id, &archive.id).unwrap();
        let source = if undo { "before/mods" } else { "after/mods" };
        assert!(!game.join("mods").exists() || !transaction.join(source).exists());
        assert!(crate::resource_transactions::legacy_launch_ready(game).is_err());
        recover(game, &fixture.batch.id).unwrap();
        let (jar, pack, bytes) = if undo { ("New Aurora", "Sky.zip", "New Night") } else { ("Aurora", "Night.zip", "Night") };
        assert_eq!(fs::read_to_string(game.join("mods/Aurora.jar")).unwrap(), jar);
        assert_eq!(fs::read_to_string(game.join("resourcepacks").join(pack)).unwrap(), bytes);
        require_launch_ready(game).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn aurora_commit_survives_a_locked_launch_marker_and_offers_cleanup() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut fixture = Aurora::new();
    let game = &fixture.game;
    let id = fixture.batch.id.clone();
    let guard = guard_path(game, &id).unwrap();
    let mut held = None;
    fixture.batch.apply(game, &fixture.transaction, None, require_no_pending, &|| Ok(()), || Ok(()), |from, to| {
        if held.is_none() {
            held = Some(fs::File::options().read(true).share_mode(1).open(&guard).unwrap());
        }
        move_file(from, to)
    }).unwrap();
    let rows = history(&game.join("mods")).unwrap();
    assert_eq!(rows[0].status, "committed");
    assert!(rows[0].can_recover);
    assert!(require_launch_ready(game).is_err());
    drop(held);
    recover(game, &id).unwrap();
    fixture.check(true);
    assert!(!history(&game.join("mods")).unwrap()[0].can_recover);
}

#[test]
fn aurora_terminal_guard_is_removed_on_restart_and_has_no_individual_undo() {
    let mut fixture = Aurora::new();
    fixture.publish();
    let game = &fixture.game;
    let id = &fixture.batch.id;
    let guard = super::super::history_root(&game.join("mods")).unwrap().join(id);
    fs::create_dir(&guard).unwrap();
    fs::write(guard.join("before"), format!("voxelight-batch:{id}")).unwrap();
    assert!(crate::resource_transactions::legacy_launch_ready(game).is_err());
    assert_eq!(history(&game.join("mods")).unwrap().len(), 1);
    assert!(crate::resource_transactions::rollback(&game.join("mods"), id).is_err());
    // While the old guard still exists the backup must retain its matching
    // terminal record as well, so startup can authenticate and remove it.
    assert!(collect_instance_files_controlled(game, None).unwrap().iter()
        .any(|file| file.relative.ends_with("journal.json")));
    assert_eq!(super::super::clear(&game.join("mods")).unwrap().removed, 0);
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = game.to_string_lossy().into_owned();
    let state = crate::state::LauncherState::test_fixture(fixture._root.path().join("data"), data, crate::storage::test_client());
    recover_interrupted(&state, game).unwrap();
    fixture.check(true);
    assert_eq!(super::super::clear(&game.join("mods")).unwrap().removed, 1);
}
