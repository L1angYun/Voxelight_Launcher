
use super::*;

#[test]
fn failed_export_removes_partial_file_and_allows_retry_without_overwriting() {
    use std::io::{Error, ErrorKind, Write};
    let root = drop_fixture();
    let path = root.path().join("report.txt");
    let failure = write_new_export(&path, |file| {
        file.write_all(b"partial")?;
        Err(Error::other("fixture write failed"))
    });
    assert_eq!(failure.unwrap_err().kind(), ErrorKind::Other);
    assert!(!path.exists());
    assert_eq!(crate::parts::file_count(root.path()), 0);
    write_new_export(&path, |file| file.write_all(b"complete")).unwrap();
    let existing = write_new_export(&path, |file| file.write_all(b"replacement"));
    assert_eq!(existing.unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(path).unwrap(), b"complete");
}

#[test]
fn export_preserves_a_destination_created_during_the_write() {
    use std::io::{ErrorKind, Write};
    let root = drop_fixture();
    let path = root.path().join("preset.json");
    let result = write_new_export(&path, |file| {
        file.write_all(b"preset")?;
        fs::File::create_new(&path)?.write_all(b"other")
    });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(path).unwrap(), b"other");
    assert_eq!(crate::parts::file_count(root.path()), 1);
}

#[test]
fn v2_server_jar_and_folder_grants_take_only_their_kind_and_peeking_keeps_them() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let jar = root.path().join("paper.jar");
    let zip = root.path().join("paper.zip");
    let folder = root.path().join("server");
    fs::write(&jar, b"jar").unwrap();
    fs::write(&zip, b"zip").unwrap();
    fs::create_dir(&folder).unwrap();
    assert!(PathUse::ServerJar.resolve(&jar).is_ok());
    assert!(PathUse::ServerJar.resolve(&zip).is_err());
    assert!(PathUse::ServerJar.resolve(&folder).is_err());
    let chosen = PathUse::ServerFolder.resolve(&folder).unwrap();
    assert!(PathUse::ServerFolder.resolve(&jar).is_err());
    assert!(PathUse::ServerFolder.resolve(&root.path().join("missing")).is_err());

    let table = PathGrants::default();
    let now = Instant::now();
    let display = crate::storage::display_profile_path(&chosen);
    table.insert_all(PathUse::ServerFolder, &[chosen.clone()], "main", now).unwrap();
    // An inspection looks without using the choice up.
    assert_eq!(table.peek_at(PathUse::ServerFolder, &display, "main", now).unwrap(), chosen);
    assert_eq!(table.peek_at(PathUse::ServerFolder, &display, "main", now).unwrap(), chosen);
    assert!(table.peek_at(PathUse::ServerJar, &display, "main", now).is_err());
    assert!(table.peek_at(PathUse::ServerFolder, &display, "other", now).is_err());
    assert!(table.peek_at(PathUse::ServerFolder, &display, "main", now + LIFE).is_err());
    // The import uses it, once.
    assert_eq!(table.consume_all(PathUse::ServerFolder, &[&display], "main", now).unwrap(), vec![chosen.clone()]);
    assert!(table.peek_at(PathUse::ServerFolder, &display, "main", now).is_err());
    // Looking renews it, so a slow form does not lose the choice.
    let renewed = PathGrants::default();
    renewed.insert_all(PathUse::ServerFolder, &[chosen.clone()], "main", now).unwrap();
    let later = now + LIFE - Duration::from_secs(1);
    renewed.peek_at(PathUse::ServerFolder, &display, "main", later).unwrap();
    assert_eq!(renewed.consume_all(PathUse::ServerFolder, &[&display], "main", now + LIFE + Duration::from_secs(1)).unwrap(), vec![chosen]);
}

#[test]
fn c5_native_grants_scope_each_file_to_intent_and_window_and_consume_once() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let selected = root.path().join("selected.png");
    let other = root.path().join("not-selected.png");
    fs::write(&selected, b"first ordinary fixture").unwrap();
    fs::write(&other, b"other ordinary fixture").unwrap();
    let selected = PathUse::Background.resolve(&selected).unwrap();
    let display = crate::storage::display_profile_path(&selected);
    let other = crate::storage::display_profile_path(&other);
    let table = PathGrants::default();
    let now = Instant::now();
    table.insert_all(PathUse::Background, &[selected.clone()], "main", now).unwrap();
    assert!(table.consume_all(PathUse::Background, &[&other], "main", now).is_err());
    assert!(table.consume_all(PathUse::InstanceIcon, &[&display], "main", now).is_err());
    assert!(table.consume_all(PathUse::Background, &[&display], "other", now).is_err());
    assert_eq!(table.consume_all(PathUse::Background, &[&display], "main", now).unwrap(), vec![selected.clone()]);
    assert!(table.consume_all(PathUse::Background, &[&display], "main", now).is_err());
    table.insert_all(PathUse::InstanceIcon, &[selected.clone()], "main", now).unwrap();
    assert!(table.peek_at(PathUse::InstanceIcon, &other, "main", now).is_err());
    assert!(table.peek_at(PathUse::InstanceIcon, &display, "other", now).is_err());
    assert_eq!(table.peek_at(PathUse::InstanceIcon, &display, "main", now).unwrap(), selected);
    assert!(table.consume_all(PathUse::InstanceIcon, &[&display], "main", now).is_ok());
    table.insert_all(PathUse::Background, &[selected], "main", now).unwrap();
    assert!(table.consume_all(PathUse::Background, &[&display], "main", now + LIFE).is_err());
}

#[test]
fn c5_native_resource_grants_are_consumed_atomically() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let selected = root.path().join("regular.jar");
    let other = root.path().join("other.jar");
    fs::write(&selected, b"fixture one").unwrap();
    fs::write(&other, b"fixture two").unwrap();
    let selected = PathUse::LocalResources.resolve(&selected).unwrap();
    let display = crate::storage::display_profile_path(&selected);
    let other = crate::storage::display_profile_path(&other);
    let table = PathGrants::default();
    let now = Instant::now();
    table.insert_all(PathUse::LocalResources, &[selected.clone()], "main", now).unwrap();
    assert!(table.consume_all(PathUse::LocalResources, &[&display, &other], "main", now).is_err());
    assert!(table.consume_all(PathUse::LocalResources, &[&display, &display], "main", now).is_err());
    assert_eq!(table.consume_all(PathUse::LocalResources, &[&display], "main", now).unwrap(), vec![selected]);
}

#[test]
fn u2_datapack_grants_accept_only_zip_files_and_consume_atomically() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let pack = root.path().join("pack.zip");
    let jar = root.path().join("mod.jar");
    let folder = root.path().join("folder");
    fs::write(&pack, b"zip").unwrap();
    fs::write(&jar, b"jar").unwrap();
    fs::create_dir(&folder).unwrap();
    let resolved = PathUse::Datapack.resolve(&pack).unwrap();
    assert!(PathUse::Datapack.resolve(&jar).is_err());
    assert!(PathUse::Datapack.resolve(&folder).is_err());
    let display = crate::storage::display_profile_path(&resolved);
    let table = PathGrants::default();
    let now = Instant::now();
    table.insert_all(PathUse::Datapack, &[resolved.clone()], "main", now).unwrap();
    assert!(table.consume_all(PathUse::LocalResources, &[&display], "main", now).is_err());
    assert_eq!(table.consume_all(PathUse::Datapack, &[&display], "main", now).unwrap(), vec![resolved]);
    assert!(table.consume_all(PathUse::Datapack, &[&display], "main", now).is_err());
}

#[test]
fn u3_dropped_files_mint_scoped_grants_only_for_supported_regular_files() {
    let root = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let jar = root.path().join("sodium.jar");
    let zip = root.path().join("pack.zip");
    let mrpack = root.path().join("modpack.mrpack");
    let png = root.path().join("skin.png");
    let txt = root.path().join("readme.txt");
    let dir = root.path().join("folder.zip");
    fs::write(&jar, b"jar").unwrap();
    fs::write(&zip, b"zip").unwrap();
    fs::write(&mrpack, b"mrpack").unwrap();
    fs::write(&png, b"png").unwrap();
    fs::write(&txt, b"txt").unwrap();
    fs::create_dir(&dir).unwrap();

    let table = PathGrants::default();
    let now = Instant::now();
    let dropped = table.grant_dropped_at(&[jar.clone(), zip.clone(), mrpack.clone(), png.clone(), txt, dir], "main", now);
    assert_eq!(dropped.mods.len(), 1);
    assert_eq!(dropped.zips.len(), 1);
    assert_eq!(dropped.modpacks.len(), 1);
    assert_eq!(dropped.skins.len(), 1);
    assert_eq!(dropped.unsupported, 2);

    // Mods & zips are granted for LocalResources; single zip is also granted for PackRead.
    assert!(table.consume_all(PathUse::LocalResources, &[&dropped.mods[0]], "main", now).is_ok());
    assert!(table.consume_all(PathUse::PackRead, &[&dropped.zips[0]], "main", now).is_ok());
    assert!(table.consume_all(PathUse::PackRead, &[&dropped.modpacks[0]], "main", now).is_ok());
    // Skin can be peeked for preview and then consumed for upload.
    assert!(table.peek_at(PathUse::Skin, &dropped.skins[0], "main", now).is_ok());
    assert!(table.consume_all(PathUse::Skin, &[&dropped.skins[0]], "main", now).is_ok());
    // Wrong window or purpose is refused.
    assert!(table.peek_at(PathUse::Skin, &dropped.skins[0], "main", now).is_err());
}

fn drop_fixture() -> crate::instances::StagingDirectory {
    crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap()
}

fn fixture_file(root: &crate::instances::StagingDirectory, name: &str) -> PathBuf {
    let path = root.path().join(name);
    fs::write(&path, name.as_bytes()).unwrap();
    path
}

#[test]
fn u3_a_later_drop_keeps_the_grants_an_open_dialog_still_uses() {
    let root = drop_fixture();
    let pack = fixture_file(&root, "pack.mrpack");
    let skin = fixture_file(&root, "skin.png");
    let note = fixture_file(&root, "readme.txt");
    let jar = fixture_file(&root, "sodium.jar");
    let folder = root.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let table = PathGrants::default();
    let now = Instant::now();

    // The import dialog keeps the dropped pack; the skin panel previews a skin.
    let packs = table.grant_dropped_at(&[pack], "main", now);
    let skins = table.grant_dropped_at(&[skin], "main", now);
    table.peek_at(PathUse::Skin, &skins.skins[0], "main", now).unwrap();
    // Then the user drops things those dialogs ignore.
    assert_eq!(table.grant_dropped_at(&[note], "main", now).unsupported, 1);
    assert_eq!(table.grant_dropped_at(&[jar], "main", now).mods.len(), 1);
    assert_eq!(table.grant_dropped_at(&[folder], "main", now).unsupported, 1);
    assert!(table.consume_all(PathUse::PackRead, &[&packs.modpacks[0]], "main", now).is_ok());
    assert!(table.consume_all(PathUse::Skin, &[&skins.skins[0]], "main", now).is_ok());
}

#[test]
fn u3_a_window_keeps_only_its_latest_drops_and_a_peek_counts_as_recent() {
    let root = drop_fixture();
    let packs = ["a", "b", "c"].map(|name| fixture_file(&root, &format!("{name}.mrpack")));
    let other = fixture_file(&root, "other.mrpack");
    let note = fixture_file(&root, "readme.txt");
    let table = PathGrants::default();
    let now = Instant::now();
    let unrelated = |count: u64| {
        for _ in 0..count {
            assert_eq!(table.grant_dropped_at(std::slice::from_ref(&note), "main", now).unsupported, 1);
        }
    };

    let first = table.grant_dropped_at(&packs, "main", now).modpacks;
    let elsewhere = table.grant_dropped_at(&[other], "other", now).modpacks;
    unrelated(RECENT_DROPS - 1);
    // The first drop is still one of the window's latest.
    assert!(table.consume_all(PathUse::PackRead, &[&first[0]], "main", now).is_ok());
    // A dialog looking at a grant keeps it with the latest drop.
    table.peek_at(PathUse::PackRead, &first[2], "main", now).unwrap();
    unrelated(1);
    assert!(
        table.consume_all(PathUse::PackRead, &[&first[1]], "main", now).is_err(),
        "a drop older than the latest {RECENT_DROPS} is released"
    );
    unrelated(RECENT_DROPS - 2);
    assert!(table.consume_all(PathUse::PackRead, &[&first[2]], "main", now).is_ok());
    // Another window's drops are its own.
    assert!(table.consume_all(PathUse::PackRead, &[&elsewhere[0]], "other", now).is_ok());
}

#[test]
fn u3_drop_grants_are_bounded_report_overflow_and_never_block_native_grants() {
    let root = drop_fixture();
    let groups = (0..RECENT_DROPS + 3)
        .map(|group| (0..100).map(|n| fixture_file(&root, &format!("g{group}-{n}.jar"))).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let skin = fixture_file(&root, "skin.png");
    let pack = fixture_file(&root, "pack.mrpack");
    let zip = fixture_file(&root, "pack.zip");
    let table = PathGrants::default();
    let now = Instant::now();

    let first = table.grant_dropped_at(&groups[0], "main", now);
    assert_eq!(first.mods.len(), 100);
    // Unconsumed drop grants do not occupy the native picker's 256 slots.
    let native = (0..MAX_GRANTS)
        .map(|n| PathUse::Background.resolve(&fixture_file(&root, &format!("native-{n}.png"))).unwrap())
        .collect::<Vec<_>>();
    for chunk in native.chunks(100) {
        table.insert_all(PathUse::Background, chunk, "main", now).unwrap();
    }

    // Large drops one after another never overflow: older drops are released.
    for group in &groups[1..] {
        let dropped = table.grant_dropped_at(group, "main", now);
        assert_eq!((dropped.mods.len(), dropped.unsupported), (100, 0));
    }
    assert!(table.consume_all(PathUse::LocalResources, &[&first.mods[0]], "main", now).is_err());

    // Several busy windows together can fill the pool: 800 grants for
    // main's latest drops, then 224 more fill it exactly.
    assert_eq!(table.grant_dropped_at(&groups[0], "w1", now).mods.len(), 100);
    assert_eq!(table.grant_dropped_at(&groups[1], "w2", now).mods.len(), 100);
    assert_eq!(table.grant_dropped_at(&groups[2][..24], "w3", now).mods.len(), 24);
    // Every refused file is reported as unsupported, of every kind,
    // instead of empty lists that look handled.
    let overflow = table.grant_dropped_at(&[skin, pack, zip, groups[3][0].clone()], "w4", now);
    assert!(overflow.skins.is_empty() && overflow.modpacks.is_empty());
    assert!(overflow.mods.is_empty() && overflow.zips.is_empty());
    assert_eq!(overflow.unsupported, 4);
    // Native choices still work with the drop pool full.
    let chosen = crate::storage::display_profile_path(&native[0]);
    assert_eq!(table.consume_all(PathUse::Background, &[&chosen], "main", now).unwrap(), vec![native[0].clone()]);
    table.insert_all(PathUse::Background, &native[..1], "main", now).unwrap();
}

#[cfg(windows)]
#[test]
fn stored_path_comparisons_ignore_only_the_verbatim_prefix() {
    let plain = r"C:\Program Files\Java\bin\javaw.exe";
    let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
    assert!(!stored_java_path_changed(plain, verbatim));
    assert!(!stored_java_path_changed(verbatim, plain));
    assert!(stored_java_path_changed(plain, r"C:\Program Files\Java\bin\java.exe"));
    // A folder can be case-sensitive on Windows, so another spelling is another choice.
    assert!(stored_java_path_changed(plain, r"C:\Program Files\Java\bin\JAVAW.exe"));
    assert!(stored_background_changed(Some(r"C:\Users\Test\background.png"), Some(r"C:\Users\Test\Background.png")));
    assert!(stored_java_path_changed("", plain));
    let plain_background = r"C:\Users\Test\background.png";
    let verbatim_background = r"\\?\C:\Users\Test\background.png";
    assert!(!stored_background_changed(Some(plain_background), Some(verbatim_background)));
    assert!(!stored_background_changed(Some(verbatim_background), Some(plain_background)));
    assert!(stored_background_changed(Some(plain_background), Some(r"C:\Users\Test\other.png")));
    assert!(stored_background_changed(None, Some(plain_background)));
    assert!(stored_background_changed(Some(plain_background), None));
    assert!(!stored_background_changed(None, None));
}

#[cfg(windows)]
#[test]
fn folder_list_change_ignores_only_the_verbatim_prefix() {
    assert!(!game_folder_roots_changed(
        &[r"\\?\C:\Games".into()],
        &[r"C:\Games".into()]
    ));
    assert!(game_folder_roots_changed(
        &[r"\\?\C:\Games".into()],
        &[r"C:\Other".into()]
    ));
}

#[test]
fn case_different_missing_folders_still_require_a_grant() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let known = base.join("FutureGame").to_string_lossy().into_owned();
    let requested = base.join("futuregame").to_string_lossy().into_owned();
    assert!(
        !game_folder_already_granted(std::slice::from_ref(&known), &[], &requested),
        "a case-only spelling is not authorization for a missing folder"
    );
    assert!(game_folder_already_granted(std::slice::from_ref(&known), &[], &known));
}

#[cfg(windows)]
#[test]
fn approved_config_matches_the_same_path_without_the_prefix() {
    use crate::models::{Config, GameFolder};
    let approved = Config {
        game_directory: r"C:\Games".into(),
        game_folders: vec![GameFolder {
            path: r"C:\Games".into(),
            active: true,
            ..Default::default()
        }],
        java_path: r"C:\Program Files\Java\bin\javaw.exe".into(),
        custom_background: Some(r"C:\Users\Test\background.png".into()),
        ..Default::default()
    };
    let mut current = approved.clone();
    current.game_directory = r"\\?\C:\Games".into();
    current.game_folders[0].path = r"\\?\C:\Games".into();
    current.java_path = r"\\?\C:\Program Files\Java\bin\javaw.exe".into();
    current.custom_background = Some(r"\\?\C:\Users\Test\background.png".into());
    assert!(approved_config_is_current(&approved, &current));
}
