use super::*;
use crate::staging::StagingDirectory;
use std::{collections::HashMap, io::Write, path::PathBuf, process::Command};

const CHILD: &str = "VOXELIGHT_TEST_WORLD_COPY_CHILD";
const REGION: &str = "region/r.0.0.mca";
const LATER: &str = "region/r.1.0.mca";

fn test_root(id: uuid::Uuid) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/world-copy-tests")
        .join(id.to_string())
}

fn test_state(root: &Path) -> LauncherState {
    LauncherState::test_fixture(root.join("profile"), Default::default(), crate::storage::test_client())
}

// Exit between two region files, with real save files already on disk.
// Unwinding a panic would let the normal staging destructor erase the evidence.
#[test]
fn world_copy_fallback_child() {
    let Ok(id) = std::env::var(CHILD) else { return };
    let id = uuid::Uuid::parse_str(&id).unwrap();
    let root = test_root(id);
    let game = root.join("game");
    let source = game.join(format!(".world-import-{id}"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let state = test_state(&root);
    let files = crate::file_inventory::collect_files(&source).unwrap();
    let target = game.join("saves/Aurora");
    crate::test_points::hook(&target.join(REGION), "world-file-published", || std::process::exit(77));
    // As in the ordinary error test, a file as the outer stage parent forces
    // the final direct-copy fallback, independently of volume rename support.
    copy_world_fallback(&state, &root.join("blocked"), &source, &target, &files).unwrap();
    panic!("expected an interrupted copy");
}

struct Interrupted {
    state: LauncherState,
    game: PathBuf,
    archive: PathBuf,
    target: PathBuf,
    root: StagingDirectory,
}

impl Interrupted {
    fn retry(&self, name: Option<&str>) -> Result<World, String> {
        import_world_inner(&self.state, &self.game, &self.archive, name.map(str::to_owned))
    }

    fn assert_preserved(&self) {
        let before = crate::file_inventory::collect_files(&self.game).unwrap();
        assert!(self.retry(Some("Aurora")).is_err());
        assert_eq!(crate::file_inventory::collect_files(&self.game).unwrap(), before);
    }

    fn pending_level(&self) -> PathBuf {
        fs::read_dir(&self.target)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|ext| ext == "part"))
            .unwrap()
    }

    fn receipt(&self) -> PathBuf {
        self.game
            .join("saves")
            .join(self.pending_level().file_name().unwrap())
            .with_extension("lock")
    }
}

fn interrupted_copy() -> Interrupted {
    let id = uuid::Uuid::new_v4();
    let root = StagingDirectory::create(test_root(id)).unwrap();
    let game = root.path().join("game");
    let source = game.join(format!(".world-import-{id}"));
    let target = game.join("saves/Aurora");
    fs::create_dir_all(source.join("region")).unwrap();
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::create_dir(root.path().join("profile")).unwrap();
    fs::write(root.path().join("blocked"), b"no outer stage").unwrap();
    let level = fastnbt::to_bytes(&HashMap::from([(
        "Data".to_string(),
        fastnbt::Value::Compound(HashMap::from([("LevelName".into(), fastnbt::Value::String("Aurora".into()))])),
    )]))
    .unwrap();
    let archive = root.path().join("world.zip");
    let mut zip = ZipWriter::new(fs::File::create_new(&archive).unwrap());
    for (name, bytes) in [("level.dat", level.as_slice()), (REGION, b"original"), (LATER, b"remaining")] {
        fs::write(source.join(name), bytes).unwrap();
        zip.start_file(format!("Aurora/{name}"), SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "world_transfer::tests::world_copy_fallback_child", "--nocapture"])
        .env(CHILD, id.to_string())
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(77), "{child:?}");
    assert_eq!(fs::read(target.join(REGION)).unwrap(), b"original");
    assert!(!target.join(LATER).exists());
    assert!(!target.join("level.dat").exists());
    Interrupted {
        state: test_state(root.path()),
        game,
        archive,
        target,
        root,
    }
}

#[test]
fn world_copy_fallback_retry_reclaims_only_the_interrupted_name() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    for name in [Some("Aurora"), None] {
        let fixture = interrupted_copy();
        let receipt = fixture.receipt();
        let world = fixture.retry(name).unwrap();
        assert_eq!(world.folder_name, "Aurora");
        assert_eq!(fs::read(fixture.target.join(REGION)).unwrap(), b"original");
        assert_eq!(fs::read(fixture.target.join(LATER)).unwrap(), b"remaining");
        assert!(fixture.target.join("level.dat").is_file());
        assert!(!receipt.exists());
        assert_eq!(crate::file_inventory::collect_files(&fixture.target).unwrap().len(), 3);
    }
}

#[test]
fn world_copy_fallback_retry_preserves_changed_files_and_published_worlds() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    for name in [REGION, "player-added.txt", "level.dat"] {
        let fixture = interrupted_copy();
        fs::write(fixture.target.join(name), b"modified").unwrap();
        fixture.assert_preserved();
    }
    let fixture = interrupted_copy();
    fs::write(fixture.pending_level(), b"modified level").unwrap();
    fixture.assert_preserved();
}

#[test]
fn world_copy_fallback_retry_requires_both_ownership_records_and_a_free_lock() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = interrupted_copy();
    let pending = fixture.pending_level();
    let lock = fixture.receipt();
    let held = crate::staging::stage_lock_options().open(&lock).unwrap();
    held.try_lock().unwrap();
    assert!(fixture.retry(Some("Aurora")).is_err());
    drop(held);
    let original = fs::read(&lock).unwrap();
    fs::write(&lock, [0; 32]).unwrap();
    fixture.assert_preserved();
    fs::remove_file(&lock).unwrap();
    fixture.assert_preserved();
    fs::write(&lock, original).unwrap();
    fs::remove_file(pending).unwrap();
    fixture.assert_preserved();
}

#[test]
fn world_copy_fallback_retry_is_bound_to_the_profile_and_destination() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = interrupted_copy();
    let copy = fixture.game.join("saves/Borealis");
    fs::create_dir_all(copy.join("region")).unwrap();
    let pending = fixture.pending_level();
    fs::copy(&pending, copy.join(pending.file_name().unwrap())).unwrap();
    fs::copy(fixture.target.join(REGION), copy.join(REGION)).unwrap();
    let before = crate::file_inventory::collect_files(&fixture.game).unwrap();
    assert!(fixture.retry(Some("Borealis")).is_err());
    let profile = fixture.root.path().join("other-profile");
    fs::create_dir(&profile).unwrap();
    let other = LauncherState::test_fixture(profile, Default::default(), crate::storage::test_client());
    assert!(import_world_inner(&other, &fixture.game, &fixture.archive, Some("Aurora".into())).is_err());
    assert_eq!(crate::file_inventory::collect_files(&fixture.game).unwrap(), before);
}

#[test]
fn world_copy_fallback_retry_never_mixes_files_from_another_archive() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = interrupted_copy();
    // The only difference is a region not yet present in the interrupted save.
    let mut zip = ZipWriter::new(fs::File::create(&fixture.archive).unwrap());
    let level = fs::read(fixture.pending_level()).unwrap();
    for (name, bytes) in [("level.dat", level.as_slice()), (REGION, b"original"), (LATER, b"different")] {
        zip.start_file(format!("Aurora/{name}"), SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    fixture.assert_preserved();
}

#[test]
fn world_copy_fallback_retry_stops_if_a_player_writes_during_recovery() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = interrupted_copy();
    let region = fixture.target.join(REGION);
    crate::test_points::hook(&fixture.target.join(LATER), "world-file-published", move || {
        fs::write(region, b"modified").unwrap();
    });
    assert!(fixture.retry(Some("Aurora")).is_err());
    assert_eq!(fs::read(fixture.target.join(REGION)).unwrap(), b"modified");
    assert!(!fixture.target.join("level.dat").exists());
}
