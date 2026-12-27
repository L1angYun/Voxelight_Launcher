use super::*;
use crate::{
    file_inventory::collect_files,
    models::Persisted,
    resource_transactions::{history, rollback, stage_commit_checked},
    staging::StagingDirectory,
    state::LauncherState,
};
use std::sync::Arc;

struct Fixture {
    _root: StagingDirectory,
    state: Arc<LauncherState>,
    mods: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-history-tests").join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let mods = root.path().join("game/mods");
        fs::create_dir_all(mods.join("shared")).unwrap();
        fs::write(mods.join("large.jar"), vec![7; 64 * 1024]).unwrap();
        fs::write(mods.join("shared/settings.txt"), b"kept").unwrap();
        fs::write(mods.join("example-1.jar"), b"example 1").unwrap();
        let state = Arc::new(LauncherState::test_fixture(root.path().join("data"), Persisted::default(), crate::storage::test_client()));
        Self { _root: root, state, mods }
    }

    /// Replaces `old` with `new` the way every install and update does.
    fn update(&self, old: &str, new: &str) -> String {
        let bytes = format!("contents of {new}");
        let (old, new) = (old.to_owned(), new.to_owned());
        tauri::async_runtime::block_on(stage_commit_checked(
            &self.state, &self.mods, &new.clone(), vec![new.clone()], None, None, |_, _, _| true,
            move |next, aside| async move {
                fs::rename(next.join(&old), aside.join(&old)).map_err(|error| error.to_string())?;
                fs::write(next.join(&new), bytes).map_err(|error| error.to_string())
            },
        ))
        .unwrap()
        .0
    }

    fn transaction(&self, id: &str) -> PathBuf {
        history_root(&self.mods).unwrap().join(id)
    }

    fn files(&self) -> Vec<FileRecord> {
        collect_files(&self.mods).unwrap()
    }
}

fn names(folder: &Path) -> Vec<String> {
    collect_files(folder).unwrap().into_iter().map(|file| file.relative).filter(|name| name != TRIMMED).collect()
}

/// An ended update the way earlier versions left it: a copy of the whole folder.
fn put_full_copy_back(fixture: &Fixture, id: &str, before: &[(&str, &[u8])]) {
    let _ = fs::remove_file(fixture.transaction(id).join(TRIMMED));
    let folder = fixture.transaction(id).join("before");
    for (name, bytes) in before {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

#[test]
fn a_finished_update_keeps_only_the_files_it_replaced() {
    let fixture = Fixture::new();
    let original = fixture.files();
    let id = fixture.update("example-1.jar", "example-2.jar");
    assert_eq!(names(&fixture.transaction(&id)), ["before/example-1.jar", "journal.json"]);
    let rolled_back = rollback(&fixture.mods, &id).unwrap();
    assert_eq!((rolled_back.status.as_str(), rolled_back.restored_files), ("rolledBack", original.len()));
    assert_eq!(fixture.files(), original, "every file is back, also the ones the history did not keep");
}

#[test]
fn updates_in_a_row_are_undone_one_by_one() {
    let fixture = Fixture::new();
    let mut states = vec![fixture.files()];
    let mut ids = Vec::new();
    for version in 1..5 {
        ids.push(fixture.update(&format!("example-{version}.jar"), &format!("example-{}.jar", version + 1)));
        states.push(fixture.files());
    }
    states.pop();
    while let (Some(id), Some(state)) = (ids.pop(), states.pop()) {
        rollback(&fixture.mods, &id).unwrap();
        assert_eq!(fixture.files(), state);
    }
}

#[test]
fn a_full_copy_of_an_earlier_version_shrinks_and_can_still_be_undone() {
    let fixture = Fixture::new();
    let original = fixture.files();
    let first = fixture.update("example-1.jar", "example-2.jar");
    put_full_copy_back(&fixture, &first, &[("large.jar", &[7; 64 * 1024]), ("shared/settings.txt", b"kept")]);
    assert_eq!(collect_files(&fixture.transaction(&first).join("before")).unwrap(), original);
    let second = fixture.update("example-2.jar", "example-3.jar");
    assert_eq!(names(&fixture.transaction(&first)), ["before/example-1.jar", "journal.json"]);
    rollback(&fixture.mods, &second).unwrap();
    rollback(&fixture.mods, &first).unwrap();
    assert_eq!(fixture.files(), original);
}

#[test]
fn an_update_undone_or_refused_keeps_only_what_it_changed_too() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let updated = fixture.files();
    // A file the player changed since keeps the update from being undone, and nothing is copied.
    fs::write(fixture.mods.join("large.jar"), b"changed").unwrap();
    let changed = fixture.files();
    let error = rollback(&fixture.mods, &id).err().unwrap();
    assert!(error.contains("拒绝自动回滚"), "{error}");
    assert_eq!(fixture.files(), changed);
    assert_eq!(names(&fixture.transaction(&id)), ["before/example-1.jar", "journal.json"]);
    fs::write(fixture.mods.join("large.jar"), vec![7; 64 * 1024]).unwrap();
    assert_eq!(fixture.files(), updated);
    rollback(&fixture.mods, &id).unwrap();
    assert_eq!(names(&fixture.transaction(&id)), ["journal.json", "rolled-forward/example-2.jar"]);
}

#[test]
fn a_damaged_kept_file_stops_the_rollback_before_anything_moves() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let updated = fixture.files();
    let kept = fixture.transaction(&id).join("before/example-1.jar");
    for (bytes, missing) in [(&b"example !"[..], false), (b"", true)] {
        fs::write(&kept, bytes).unwrap();
        if missing {
            fs::remove_file(&kept).unwrap();
        }
        let error = rollback(&fixture.mods, &id).err().unwrap();
        assert!(error.contains("原始资源备份校验失败"), "{error}");
        assert_eq!(fixture.files(), updated);
    }
    fs::write(&kept, b"example 1").unwrap();
    rollback(&fixture.mods, &id).unwrap();
}

#[test]
fn a_rollback_stopped_while_it_refills_can_be_repeated() {
    let fixture = Fixture::new();
    let original = fixture.files();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    let journal = read_journal(&transaction.join("journal.json"), &fixture.mods).unwrap();
    refill(&fixture.mods, &transaction, &journal).unwrap();
    assert_eq!(collect_files(&transaction.join("before")).unwrap(), original);
    // The launcher ended with one file copied and another half written.
    fs::remove_file(transaction.join("before/shared/settings.txt")).unwrap();
    fs::write(transaction.join(REFILL), b"ke").unwrap();
    rollback(&fixture.mods, &id).unwrap();
    assert_eq!(fixture.files(), original);
    // The same stop, but the player goes on updating instead.
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    refill(&fixture.mods, &transaction, &read_journal(&transaction.join("journal.json"), &fixture.mods).unwrap()).unwrap();
    fs::write(transaction.join(REFILL), b"ke").unwrap();
    fixture.update("example-2.jar", "example-3.jar");
    assert_eq!(names(&transaction), ["before/example-1.jar", "journal.json"]);
}

#[test]
fn a_kept_file_that_is_not_the_recorded_one_is_never_removed() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    put_full_copy_back(&fixture, &id, &[("large.jar", b"someone put another file here"), ("shared/note.txt", b"mine")]);
    fixture.update("example-2.jar", "example-3.jar");
    assert_eq!(
        names(&fixture.transaction(&id)),
        ["before/example-1.jar", "before/large.jar", "before/shared/note.txt", "journal.json"],
    );
}

/// An earlier version left the replaced file twice. While `before` is not whole, the other copy may
/// be the only good one.
#[test]
fn nothing_goes_while_the_copy_that_undoing_needs_is_damaged() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    put_full_copy_back(&fixture, &id, &[("example-1.jar", b"example !"), ("large.jar", &[7; 64 * 1024])]);
    let aside = fixture.transaction(&id).join("staged-replaced");
    fs::create_dir(&aside).unwrap();
    fs::write(aside.join("example-1.jar"), b"example 1").unwrap();
    let left = names(&fixture.transaction(&id));
    fixture.update("example-2.jar", "example-3.jar");
    assert_eq!(names(&fixture.transaction(&id)), left);
    fs::write(fixture.transaction(&id).join("before/example-1.jar"), b"example 1").unwrap();
    fixture.update("example-3.jar", "example-4.jar");
    assert_eq!(names(&fixture.transaction(&id)), ["before/example-1.jar", "journal.json"]);
}

/// The names the launcher writes to can lead somewhere else.
#[test]
fn reducing_and_undoing_never_write_through_a_link() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    let outside = fixture.mods.parent().unwrap().join("outside.txt");
    fs::write(&outside, b"not ours").unwrap();
    for name in [TRIMMED, REFILL] {
        let _ = fs::remove_file(transaction.join(name));
        fs::hard_link(&outside, transaction.join(name)).unwrap();
    }
    trim(&transaction, &read_journal(&transaction.join("journal.json"), &fixture.mods).unwrap()).unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"not ours");
    let _ = fs::remove_file(transaction.join(REFILL));
    fs::hard_link(&outside, transaction.join(REFILL)).unwrap();
    rollback(&fixture.mods, &id).unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"not ours");
}

/// Two launchers can share a game folder. One began to undo the update after the other had
/// listed it for removal.
#[test]
fn an_update_that_is_in_use_again_comes_back_before_anything_is_removed() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    let path = transaction.join("journal.json");
    let mut journal = read_journal(&path, &fixture.mods).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();
    let left = names(&transaction);
    assert!(remove(&history_root(&fixture.mods).unwrap(), &transaction).is_err());
    assert_eq!(names(&transaction), left);
}

/// The launcher ended right after it had taken such an update out of the history.
#[test]
fn an_update_in_use_is_put_back_instead_of_being_swept() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    let path = transaction.join("journal.json");
    let mut journal = read_journal(&path, &fixture.mods).unwrap();
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).unwrap();
    let left = names(&transaction);
    let gone = transaction.with_file_name(format!("{REMOVED_UPDATE}{id}"));
    fs::rename(&transaction, &gone).unwrap();
    assert!(!crate::file_inventory::finished_update(&gone), "a backup must hold it");
    assert_eq!(clear(&fixture.mods).unwrap(), ClearedHistory::default());
    assert_eq!(names(&transaction), left);
}

/// Whoever swaps the folders of an instance removes the old one only when nothing was left behind.
#[test]
fn history_that_cannot_be_read_right_now_counts_as_left_behind() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let (from, to) = (fixture.mods.parent().unwrap(), fixture.mods.parent().unwrap().with_file_name("new"));
    fs::create_dir(&to).unwrap();
    let journal = fixture.transaction(&id).join("journal.json");
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&journal).unwrap();
    assert!(!carry_over(from, &to));
    drop(held);
    assert!(journal.is_file());
    assert!(carry_over(from, &to));
    assert!(to.join(".launcher-resource-history/mods").join(&id).join("journal.json").is_file());
}

/// Two launchers can have the same game folder.
#[test]
fn only_one_launcher_changes_the_history_at_a_time() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let root = history_root(&fixture.mods).unwrap();
    let (files, left) = (fixture.files(), names(&fixture.transaction(&id)));
    let held = hold(&root).unwrap();
    assert!(clear(&fixture.mods).is_err());
    assert!(rollback(&fixture.mods, &id).is_err());
    assert_eq!((fixture.files(), names(&fixture.transaction(&id))), (files, left));
    drop(held);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "nothing of it stays");
    rollback(&fixture.mods, &id).unwrap();
    assert_eq!(clear(&fixture.mods).unwrap().removed, 1);
}

/// The same update can have lost its files on the other side.
#[test]
fn an_update_that_is_there_already_must_hold_the_same_files() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let (from, to) = (fixture.mods.parent().unwrap(), fixture.mods.parent().unwrap().with_file_name("new"));
    let place = to.join(".launcher-resource-history/mods").join(&id);
    for name in names(&fixture.transaction(&id)) {
        fs::create_dir_all(place.join(&name).parent().unwrap()).unwrap();
        fs::copy(fixture.transaction(&id).join(&name), place.join(&name)).unwrap();
    }
    assert!(carry_over(from, &to));
    fs::write(place.join("before/example-1.jar"), b"damaged").unwrap();
    assert!(!carry_over(from, &to));
    assert!(fixture.transaction(&id).join("before/example-1.jar").is_file());
}

#[test]
fn a_copy_that_cannot_be_read_right_now_is_reduced_later() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    put_full_copy_back(&fixture, &id, &[("large.jar", &[7; 64 * 1024])]);
    let large = fixture.transaction(&id).join("before/large.jar");
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(&large).unwrap();
    tidy(&fixture.mods);
    drop(held);
    assert!(large.is_file());
    tidy(&fixture.mods);
    assert!(!large.exists());
}

/// Earlier versions can have left many gigabytes, and nothing else runs meanwhile.
#[test]
fn a_long_history_is_reduced_over_several_updates() {
    let fixture = Fixture::new();
    let ids = [fixture.update("example-1.jar", "example-2.jar"), fixture.update("example-2.jar", "example-3.jar")];
    for id in &ids {
        put_full_copy_back(&fixture, id, &[("large.jar", &[7; 64 * 1024])]);
    }
    let full = || ids.iter().filter(|id| fixture.transaction(id).join("before/large.jar").exists()).count();
    tidy_within(&fixture.mods, Duration::ZERO);
    assert_eq!(full(), 1, "each time at least one");
    tidy_within(&fixture.mods, Duration::ZERO);
    assert_eq!(full(), 0);
}

#[test]
fn clearing_reports_only_what_it_freed() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    let held = transaction.join("before/example-1.jar");
    let (size, all) = (fs::metadata(&held).unwrap().len(), folder_size(&transaction));
    // Shared for deleting its folder's name, not for deleting the file.
    let open = fs::OpenOptions::new().read(true).share_mode(1).open(&held).unwrap();
    match clear(&fixture.mods) {
        Ok(cleared) => assert_eq!(cleared.freed_bytes, all - size),
        Err(_) => assert!(transaction.is_dir()),
    }
    drop(open);
    tidy(&fixture.mods);
}

#[test]
fn an_interrupted_update_is_never_reduced_cleared_or_hidden() {
    let fixture = Fixture::new();
    let id = fixture.update("example-1.jar", "example-2.jar");
    let transaction = fixture.transaction(&id);
    put_full_copy_back(&fixture, &id, &[("large.jar", &[7; 64 * 1024]), ("shared/settings.txt", b"kept")]);
    let path = transaction.join("journal.json");
    let mut journal = read_journal(&path, &fixture.mods).unwrap();
    for status in ["staged", "parking", "committing", "rollingBack", "recoveryRequired"] {
        journal.status = status.into();
        save_journal(&path, &journal).unwrap();
        let before = names(&transaction);
        tidy(&fixture.mods);
        trim(&transaction, &journal).unwrap();
        assert_eq!(clear(&fixture.mods).unwrap(), ClearedHistory::default(), "{status}");
        assert_eq!(names(&transaction), before, "{status}");
        assert!(history(&fixture.mods).unwrap()[0].can_recover, "{status}");
    }
}

#[test]
fn the_history_says_what_it_takes_and_can_be_cleared() {
    let fixture = Fixture::new();
    fixture.update("example-1.jar", "example-2.jar");
    let last = fixture.update("example-2.jar", "example-3.jar");
    let rows = history(&fixture.mods).unwrap();
    let sizes: Vec<_> = rows.iter().map(|row| folder_size(&fixture.transaction(&row.update_id))).collect();
    assert_eq!(rows.iter().map(|row| row.size_bytes).collect::<Vec<_>>(), sizes);
    assert!(sizes.iter().all(|&size| size > 0 && size < 64 * 1024), "{sizes:?}");
    // What an earlier cleanup could not remove goes with it, and is no update.
    let root = history_root(&fixture.mods).unwrap();
    let left = root.join(format!("{REMOVED_UPDATE}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(left.join("before")).unwrap();
    assert_eq!(history(&fixture.mods).unwrap().len(), 2);
    let files = fixture.files();
    assert_eq!(clear(&fixture.mods).unwrap(), ClearedHistory { removed: 2, freed_bytes: sizes.iter().sum() });
    assert!(!root.parent().unwrap().exists(), "nothing of it stays");
    assert_eq!(fixture.files(), files);
    assert!(history(&fixture.mods).unwrap().is_empty());
    assert!(rollback(&fixture.mods, &last).is_err());
    assert_eq!(clear(&fixture.mods).unwrap(), ClearedHistory::default());
}

#[test]
fn only_old_updates_beyond_the_newest_ones_go_by_themselves() {
    let fixture = Fixture::new();
    let root = history_root(&fixture.mods).unwrap();
    let now = SystemTime::now();
    // By the time in the journal: a restored folder has new file times.
    let put = |days: u64, status: &str| {
        let id = uuid::Uuid::new_v4().to_string();
        let path = journal_path(&root, &id).unwrap();
        save_journal(&path, &Journal {
            id: id.clone(), name: "Fixture".into(), created_at: chrono::DateTime::<chrono::Utc>::from(now - Duration::from_secs(days * 24 * 60 * 60)).to_rfc3339(), status: status.into(),
            directory: String::new(), projects: vec![], before_exists: true, returning_inventory: None, before: vec![], after: vec![],
        }).unwrap();
        id
    };
    let interrupted = put(400, "parking");
    let kept: Vec<_> = (0..KEPT_UPDATES as u64).map(|index| put(100 + index, "committed")).collect();
    let old = put(300, "committed");
    tidy(&fixture.mods);
    let left = |id: &String| root.join(id).is_dir();
    assert!(kept.iter().all(left) && left(&interrupted) && !left(&old));
    // More updates than that within a month all stay.
    let recent: Vec<_> = (0..KEPT_UPDATES as u64).map(|index| put(index % 29, "committed")).collect();
    tidy(&fixture.mods);
    assert!(recent.iter().all(left) && left(&interrupted) && !kept.iter().any(left));
    // Updates that failed or were undone never push out one that can still be undone.
    for id in &recent {
        fs::remove_dir_all(root.join(id)).unwrap();
    }
    let undoable = put(200, "committed");
    let closed: Vec<_> = ["failed", "recovered", "rolledBack"].iter().cycle().take(KEPT_UPDATES + 5)
        .enumerate().map(|(index, status)| put(40 + index as u64, status)).collect();
    tidy(&fixture.mods);
    assert!(left(&undoable));
    assert_eq!(closed.iter().filter(|id| left(id)).count(), KEPT_UPDATES);
}

#[test]
fn a_locked_file_does_not_fail_the_update_and_goes_with_a_later_one() {
    let fixture = Fixture::new();
    let first = fixture.update("example-1.jar", "example-2.jar");
    put_full_copy_back(&fixture, &first, &[("large.jar", &[7; 64 * 1024])]);
    let open = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(1).open(fixture.transaction(&first).join("before/large.jar")).unwrap()
    };
    let second = fixture.update("example-2.jar", "example-3.jar");
    assert!(names(&fixture.transaction(&first)).contains(&"before/large.jar".into()));
    drop(open);
    fixture.update("example-3.jar", "example-4.jar");
    for id in [first, second] {
        assert_eq!(names(&fixture.transaction(&id)).len(), 2);
    }
}
