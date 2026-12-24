use crate::{
    file_inventory::{collect_files, copy_snapshot},
    instance_backups::write_archive_controlled, instance_scan::complete_version_listing, instances::*,
    storage::publish_archive_file,
};
use uuid::Uuid;

#[test]
fn version_listing_must_finish_without_an_error_or_a_cutoff() {
    assert!(complete_version_listing((0..20_000).map(Ok)));
    assert!(!complete_version_listing((0..20_001).map(Ok)));
    assert!(!complete_version_listing([Ok(()), Err(std::io::ErrorKind::PermissionDenied.into())].into_iter()));
}

#[test]
fn instance_fields_are_checked_before_consuming_the_icon_selection() {
    let (_, body) = include_str!("../instances.rs").split_once("pub async fn update_instance(").unwrap();
    let body = crate::storage::executable_source(body.split_once("\n}").unwrap().0);
    let icon = body.find("grants.consume(PathUse::InstanceIcon").unwrap();
    for check in [
        "runtime_memory_changes(", "validate_game_save(", "validate_instance_memory(",
        "validate_changed_heap_arguments(", "window_size_changes(", "validate_name(",
        "category.chars().count()", "notes.chars().count()",
    ] {
        assert!(body.find(check).unwrap() < icon, "{check}");
    }
}

#[test]
fn c5_instance_memory_changes_validate_modes_inherit_and_reset() {
    let apply = |changes: Vec<(String, Value)>, start: Instance| {
        let mut row = start;
        replace_metadata(&mut row, &changes).unwrap();
        row
    };
    let start = Instance {
        max_memory_mb: Some(6144), memory_mode: Some("manual".into()), min_memory_mb: Some(1024),
        ..Default::default()
    };
    assert!(runtime_memory_changes(false, None, Some("bogus".into()), None, false, false).is_err());
    assert!(runtime_memory_changes(false, Some(256), None, None, false, false).is_err());
    let inherit = apply(runtime_memory_changes(false, Some(4096), Some("inherit".into()), None, false, false).unwrap(), start.clone());
    assert_eq!((inherit.max_memory_mb, inherit.memory_mode.as_deref()), (None, None),
        "inherit must not leave a max that the legacy rule reads as manual");
    let reset = apply(runtime_memory_changes(true, None, None, None, false, false).unwrap(), start.clone());
    assert_eq!((reset.max_memory_mb, reset.memory_mode.as_deref(), reset.min_memory_mb), (None, None, None));
    let auto = apply(runtime_memory_changes(false, Some(6144), Some("auto".into()), None, false, false).unwrap(), start.clone());
    assert_eq!((auto.max_memory_mb, auto.memory_mode.as_deref(), auto.min_memory_mb), (Some(6144), Some("auto"), Some(1024)));
    let cleared = apply(runtime_memory_changes(false, None, None, None, true, false).unwrap(), start.clone());
    assert_eq!(cleared.min_memory_mb, None);
    let no_max = apply(runtime_memory_changes(false, None, Some("manual".into()), None, false, true).unwrap(), start.clone());
    assert_eq!((no_max.memory_mode.as_deref(), no_max.max_memory_mb, no_max.min_memory_mb), (Some("manual"), None, Some(1024)));
    let set = apply(runtime_memory_changes(false, None, None, Some(2048), false, false).unwrap(), start);
    assert_eq!(set.min_memory_mb, Some(2048));
}

#[test]
fn m08_file_inventory_declines_deep_empty_directories() {
    let root = StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let leaf = (0..65).fold(root.path().to_owned(), |path, _| path.join("d"));
    std::fs::create_dir_all(leaf).unwrap();
    let result = collect_files(root.path());
    assert!(result.unwrap_err().contains("64"));
}

#[test]
fn clone_is_verified_and_existing_destination_is_preserved() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    let source = root.join("original");
    let copy = root.join("clone");
    fs::create_dir_all(source.join("saves/world")).unwrap();
    fs::write(source.join("saves/world/level.dat"), b"user world").unwrap();
    fs::create_dir(source.join(".launcher-temp")).unwrap();
    fs::write(source.join(".launcher-temp/world-import-data"), b"world import data").unwrap();
    let records = collect_files(&source).unwrap();
    copy_snapshot(&source, &copy, &records).unwrap();
    assert_eq!(
        fs::read(copy.join(".launcher-temp/world-import-data")).unwrap(),
        b"world import data"
    );
    assert_eq!(collect_files(&copy).unwrap(), records);
    assert!(copy_snapshot(&source, &copy, &records).is_err());
    assert_eq!(
        fs::read(copy.join("saves/world/level.dat")).unwrap(),
        b"user world"
    );
    assert!(
        root.is_absolute()
            && root.starts_with(&parent)
            && root.file_name().unwrap().to_string_lossy().len() == 36
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn c5_final_publisher_keeps_destination_created_after_preflight() {
    let fixture = StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(Uuid::new_v4().to_string())).unwrap();
    let source = fixture.path().join("owned.part");
    let destination = fixture.path().join("saved.zip");
    fs::write(&source, b"new temporary bytes").unwrap();
    assert!(!destination.exists());
    fs::write(&destination, b"user-owned bytes").unwrap();
    let result = publish_archive_file(&source, &destination);
    assert!(result.is_err(), "the final move itself must refuse replacement");
    assert_eq!(fs::read(&destination).unwrap(), b"user-owned bytes");
    assert_eq!(fs::read(&source).unwrap(), b"new temporary bytes");
}

#[test]
fn archive_output_never_overwrites_existing_user_file() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let output = root.join("my-backup.zip");
    fs::write(&output, b"original backup").unwrap();
    assert!(
        write_archive_controlled(&root, &output, &[], "launcher-backup.json", b"{}", None)
            .is_err()
    );
    assert_eq!(fs::read(&output).unwrap(), b"original backup");
    assert!(
        root.is_absolute()
            && root.starts_with(&parent)
            && root.file_name().unwrap().to_string_lossy().len() == 36
    );
    fs::remove_dir_all(root).unwrap();
}
