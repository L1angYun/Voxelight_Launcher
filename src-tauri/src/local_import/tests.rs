use super::*;
use crate::{
    datapacks::import_world_datapacks_in_root, resource_recovery::recover_interrupted_resources,
    resource_transactions::require_launch_ready, state::SameRootFixture,
};
use std::{
    io::Write,
    panic::{catch_unwind, AssertUnwindSafe},
};
use zip::{write::SimpleFileOptions, ZipWriter};

fn archive(fixture: &SameRootFixture, name: &str) -> String {
    let path = fixture.root().join(name);
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let entry = if name.ends_with(".jar") { "fabric.mod.json" } else { "pack.mcmeta" };
    zip.start_file(entry, SimpleFileOptions::default()).unwrap();
    zip.write_all(br#"{"pack":{}}"#).unwrap();
    zip.finish().unwrap();
    path.to_string_lossy().into_owned()
}

// Unwind immediately after the first rename, skipping the importer's Result
// error handler. Like an abrupt exit, this releases any open file handles.
fn interrupt(run: impl FnOnce()) {
    PUBLISHED.set(Some(Box::new(|_| panic!("interrupted publication"))));
    let error = catch_unwind(AssertUnwindSafe(run)).unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"interrupted publication"));
}

fn interrupted_resources(fixture: &SameRootFixture) -> [String; 3] {
    let paths = ["Aurora.jar", "Library.jar", "Clouds.zip"].map(|name| archive(fixture, name));
    let plan = plan_local_imports(&fixture.game, &paths, "auto").unwrap();
    interrupt(|| {
        let _ = copy_local_imports(&fixture.state, plan);
    });
    assert!(fixture.game.join("mods/Aurora.jar").is_file());
    assert!(!fixture.game.join("mods/Library.jar").exists());
    paths
}

#[test]
fn interrupted_selection_blocks_launch_until_restart_reverses_the_whole_import() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = interrupted_resources(&fixture);
    assert!(require_launch_ready(&fixture.game).is_err());
    recover_interrupted_resources(&fixture.state);
    recover_interrupted_resources(&fixture.state);
    require_launch_ready(&fixture.game).unwrap();
    for folder in ["mods", "resourcepacks"] {
        assert_eq!(crate::parts::file_count(fixture.game.join(folder)), 0);
    }
    // Reusing these exact names immediately must also allow a second recovery.
    let plan = plan_local_imports(&fixture.game, &paths, "auto").unwrap();
    interrupt(|| {
        let _ = copy_local_imports(&fixture.state, plan);
    });
    recover_interrupted_resources(&fixture.state);
    require_launch_ready(&fixture.game).unwrap();
    let plan = plan_local_imports(&fixture.game, &paths, "auto").unwrap();
    assert_eq!(copy_local_imports(&fixture.state, plan).unwrap().len(), 3);
    require_launch_ready(&fixture.game).unwrap();
    recover_interrupted_resources(&fixture.state);
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 2);
    assert!(fixture.game.join("resourcepacks/Clouds.zip").is_file());
}

#[test]
fn interrupted_selection_preserves_identical_replacements_and_unpublished_collisions() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    for identical in [true, false] {
        let fixture = SameRootFixture::new();
        let paths = interrupted_resources(&fixture);
        let first = fixture.game.join("mods/Aurora.jar");
        let later = fixture.game.join("mods/Library.jar");
        // Keep the original elsewhere so a replacement cannot be mistaken
        // for the original merely because both archives have the same digest.
        fs::rename(&first, fixture.root().join("mine.jar")).unwrap();
        let personal = if identical { fs::read(&paths[0]).unwrap() } else { b"my file".to_vec() };
        fs::write(&first, &personal).unwrap();
        fs::copy(&paths[1], &later).unwrap();
        recover_interrupted_resources(&fixture.state);
        assert_eq!(fs::read(&first).unwrap(), personal);
        assert_eq!(fs::read(&later).unwrap(), fs::read(&paths[1]).unwrap());
        assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 2);
        assert_eq!(crate::parts::file_count(fixture.game.join("resourcepacks")), 0);
        require_launch_ready(&fixture.game).unwrap();
    }
}

#[test]
fn interrupted_selection_does_not_recover_into_a_running_game() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    interrupted_resources(&fixture);
    fixture.mark_running();
    recover_interrupted_resources(&fixture.state);
    assert!(fixture.game.join("mods/Aurora.jar").is_file());
    assert!(require_launch_ready(&fixture.game).is_err());
}

#[test]
fn interrupted_selection_can_retry_world_datapacks_without_a_startup_scan() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let world = fixture.game.join("saves/Survival");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"world").unwrap();
    let paths = ["Sky.ZIP", "Animals.zip"].map(|name| archive(&fixture, name));
    let import = || import_world_datapacks_in_root(&fixture.state, &fixture.game, "Survival", paths.to_vec());
    interrupt(|| {
        let _ = import();
    });
    assert!(world.join("datapacks/Sky.zip").is_file());
    assert!(require_launch_ready(&fixture.game).is_err());
    let data = fixture.state.snapshot().unwrap();
    let profile = fixture.root().join("fresh-profile");
    fs::create_dir(&profile).unwrap();
    let restarted = LauncherState::test_fixture(profile, data, crate::storage::test_client());
    let result = import_world_datapacks_in_root(&restarted, &fixture.game, "Survival", paths.to_vec());
    assert_eq!(result.unwrap().len(), 2);
    assert_eq!(crate::parts::file_count(world.join("datapacks")), 2);
    require_launch_ready(&fixture.game).unwrap();
}

#[test]
fn recovery_keeps_personal_staged_files_and_does_not_sweep_by_name() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = interrupted_resources(&fixture);
    let directory = fixture.game.join("resourcepacks");
    let part = fs::read_dir(&directory)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "part"))
        .unwrap();
    let other = directory.join(format!(".resource-import-{}.part", uuid::Uuid::new_v4()));
    fs::rename(&part, &other).unwrap();
    fs::copy(&paths[2], &part).unwrap();
    let first = fixture.game.join("mods/Aurora.jar");
    fs::write(&first, b"edited in place").unwrap();
    recover_interrupted_resources(&fixture.state);
    let expected = fs::read(&paths[2]).unwrap();
    assert_eq!(fs::read(&part).unwrap(), expected);
    assert_eq!(fs::read(&other).unwrap(), expected);
    assert_eq!(fs::read(&first).unwrap(), b"edited in place");
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 1);
    require_launch_ready(&fixture.game).unwrap();
}

#[test]
fn recovery_waits_for_an_active_import_and_leaves_committed_files_alone() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = ["Aurora.jar", "Library.jar"].map(|name| archive(&fixture, name));
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    let game = fixture.game.clone();
    let state = Arc::new(fixture.state);
    let other = state.clone();
    PUBLISHED.set(Some(Box::new(move |first| {
        recover_interrupted_resources(&other);
        assert!(first.is_file());
        assert!(require_launch_ready(&game).is_err());
    })));
    assert_eq!(copy_local_imports(&state, plan).unwrap().len(), 2);
    recover_interrupted_resources(&state);
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 2);
    require_launch_ready(&fixture.game).unwrap();
}

#[cfg(windows)]
#[test]
fn rollback_rechecks_file_identity_when_a_scanner_releases_a_same_content_replacement() {
    use std::os::windows::fs::OpenOptionsExt;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = ["Aurora.jar", "Library.jar"].map(|name| archive(&fixture, name));
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    let first = plan[0].destination.clone();
    fs::create_dir_all(first.parent().unwrap()).unwrap();
    fs::write(&plan[1].destination, b"another mod").unwrap();
    PUBLISHED.set(Some(Box::new(|path| {
        let original = path.to_path_buf();
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
        crate::storage::ON_SHARING_VIOLATION.set(Some(Box::new(move || {
            drop(held);
            let moved = original.with_extension("mine");
            fs::rename(&original, &moved).unwrap();
            fs::copy(&moved, &original).unwrap();
        })));
    })));
    let error = copy_local_imports(&fixture.state, plan).err().unwrap();
    assert!(crate::storage::ON_SHARING_VIOLATION.take().is_none());
    assert_eq!(fs::read(&first).unwrap(), fs::read(&paths[0]).unwrap());
    assert_eq!(error.params["imported"], serde_json::json!(["Aurora.jar"]));
    recover_interrupted_resources(&fixture.state);
    assert!(first.is_file());
}

#[test]
fn invalid_import_record_stays_untouched_and_only_blocks_its_game() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let journal = fixture.game.join(".launcher-local-import.json");
    let personal = b"unrelated personal record";
    fs::write(&journal, personal).unwrap();
    let paths = ["Aurora.jar", "Library.jar"].map(|name| archive(&fixture, name));
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    let failure = copy_local_imports(&fixture.state, plan).err().unwrap();
    assert_eq!(failure.code, "resource.importInterrupted");
    recover_interrupted_resources(&fixture.state);
    assert_eq!(fs::read(&journal).unwrap(), personal);
    assert!(!fixture.game.join("mods/Aurora.jar").exists());
    assert!(require_launch_ready(&fixture.game).is_err());
    require_launch_ready(fixture.game.parent().unwrap()).unwrap();
}

#[cfg(windows)]
#[test]
fn interrupted_selection_retries_after_a_published_file_was_in_use() {
    use std::os::windows::fs::OpenOptionsExt;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    interrupted_resources(&fixture);
    let first = fixture.game.join("mods/Aurora.jar");
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&first).unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(require_launch_ready(&fixture.game).is_err());
    assert!(first.is_file());
    drop(held);
    recover_interrupted_resources(&fixture.state);
    require_launch_ready(&fixture.game).unwrap();
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 0);
    assert_eq!(crate::parts::file_count(fixture.game.join("resourcepacks")), 0);
}

#[test]
fn a_changed_import_record_cannot_redirect_cleanup_or_release_launch() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = interrupted_resources(&fixture);
    let journal = fixture.game.join(".launcher-local-import.json");
    let original = fs::read_to_string(&journal).unwrap();
    assert!(original.contains("Aurora.jar"));
    assert!(!original.contains(&fixture.root().to_string_lossy().replace('\\', "\\\\")));
    let my_file = fixture.game.join("mods/Personal.jar");
    fs::copy(&paths[0], &my_file).unwrap();
    for new_name in ["Personal.jar", "../Personal.jar"] {
        fs::write(&journal, original.replace("Aurora.jar", new_name)).unwrap();
        recover_interrupted_resources(&fixture.state);
        assert!(require_launch_ready(&fixture.game).is_err());
        assert!(crate::resource_transactions::require_no_pending(&fixture.game.join("mods")).is_err());
        assert!(fixture.game.join("mods/Aurora.jar").is_file());
        assert_eq!(fs::read(&my_file).unwrap(), fs::read(&paths[0]).unwrap());
    }
    fs::write(&journal, original).unwrap();
    recover_interrupted_resources(&fixture.state);
    require_launch_ready(&fixture.game).unwrap();
    assert!(!fixture.game.join("mods/Aurora.jar").exists());
    assert!(my_file.is_file());
}

#[test]
fn recovery_keeps_a_new_link_to_a_file_the_player_has_kept_elsewhere() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = interrupted_resources(&fixture);
    let original = fixture.game.join("mods/Aurora.jar");
    let personal = fixture.root().join("my-mod.jar");
    fs::rename(&original, &personal).unwrap();
    fs::hard_link(&personal, &original).unwrap();
    recover_interrupted_resources(&fixture.state);
    for path in [&original, &personal] {
        assert_eq!(fs::read(path).unwrap(), fs::read(&paths[0]).unwrap());
    }
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 1);
    require_launch_ready(&fixture.game).unwrap();
}

#[test]
fn recovery_keeps_an_identical_archive_saved_over_the_published_file() {
    use std::time::{Duration, UNIX_EPOCH};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = SameRootFixture::new();
    let paths = interrupted_resources(&fixture);
    let destination = fixture.game.join("mods/Aurora.jar");
    // Saving a copy in place can keep both the file ID and its bytes.
    let bytes = fs::read(&paths[0]).unwrap();
    fs::write(&destination, &bytes).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&destination).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_680_000_000)).unwrap();
    drop(file);
    recover_interrupted_resources(&fixture.state);
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    assert_eq!(crate::parts::file_count(fixture.game.join("mods")), 1);
    require_launch_ready(&fixture.game).unwrap();
}
