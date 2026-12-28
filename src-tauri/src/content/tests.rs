use base64::{Engine, engine::general_purpose::STANDARD};
use crate::{
    content::*,
    datapacks::{MAX_PACK_MCMETA_BYTES, delete_world_datapack_in_root, dir_size_bounded, import_world_datapacks_in_root, list_world_datapacks_in_root, read_datapack_entry, sweep_removed_packs, toggle_failure, toggle_world_datapack_in_root},
    default_skins::{ALEX_SKIN_PATHS, STEVE_SKIN_PATHS, load_default_skin, open_verified_client, preview_client_file, read_client_skin},
    errors::content::{DATAPACK_EXISTS, DATAPACK_INVALID, DATAPACK_MANIFEST_CONFLICT, DATAPACK_NOT_FOUND, SCREENSHOT_INVALID},
    instance_guards::stopped_game_root,
    local_import::{LocalImport, copy_local_imports, import_verified_files, plan_local_imports},
    screenshots::list_screenshots_in_root, storage::retry_transient_io,
    world_transfer::{WORLD_MANIFEST, backup_world_inner, copy_world_fallback, copy_world_files, import_world_inner, inspect_world_archive, inspect_world_archive_limits},
};
use serde_json::json;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/content-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    root
}
#[test]
fn a4_world_writers_check_running_before_writing_and_after_taking_the_lock() {
    let source = concat!(
        include_str!("../datapacks.rs"),
        include_str!("../local_import.rs"),
        include_str!("../world_transfer.rs"),
    );
    for (prefix, command) in [
        ("pub async fn ", "backup_world"),
        ("pub async fn ", "import_world"),
        ("pub async fn ", "import_local_resources"),
        ("pub(crate) async fn ", "import_world_datapacks_for_state"),
        ("pub(crate) async fn ", "toggle_world_datapack_for_state"),
        ("pub async fn ", "delete_world_datapack"),
    ] {
        let (_, body) = source.split_once(&format!("{prefix}{command}(")).unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let body = &crate::storage::executable_source(body);
        // A named binding keeps the lock held; `let _ =` would drop it at once.
        let acquire = match command {
            "import_world_datapacks_for_state" => "let operation = state.operation.clone().lock_owned()",
            "toggle_world_datapack_for_state" | "delete_world_datapack" => "let operation = state.local_game_operation(",
            _ => "let _guard = state.operation.lock()",
        };
        let lock = body.find(acquire).expect(command);
        let held = lock + body[lock..].find(".await;").expect(command);
        let resolve = body.find("let (root, instance_id) = game_root(").expect(command);
        let guard = body
            .find("let root = stopped_game_root(&state, &root, instance_id.as_deref())?;")
            .or_else(|| body.find("let root = stopped_game_root(state, &root, instance_id.as_deref())?;"))
            .expect(command);
        let spawn = body.find("tokio::task::spawn_blocking").expect(command);
        assert!(held < resolve && resolve < guard && guard < spawn, "{command}");
        if command == "import_world_datapacks_for_state" {
            assert!(body[guard..spawn].contains("state.private_game_work(operation, &root)"));
            assert!(body[spawn..].contains("let _guard = work;"));
        } else if command == "toggle_world_datapack_for_state" || command == "delete_world_datapack" {
            assert!(body[spawn..].contains("let _guard = operation;"));
        }
        if command == "import_world" {
            let validate = body.find("checked_absolute(Path::new(&path))").unwrap();
            assert!(resolve < validate && validate < guard, "ZIP validation precedes detection");
        }
    }
    let (_, import_cmd) = source.split_once("pub async fn import_world_datapacks(").unwrap();
    let (import_cmd, _) = import_cmd.split_once("\n}").unwrap();
    assert!(import_cmd.contains("import_world_datapacks_for_state("));
    let (_, toggle_cmd) = source.split_once("pub async fn toggle_world_datapack(").unwrap();
    let (toggle_cmd, _) = toggle_cmd.split_once("\n}").unwrap();
    assert!(toggle_cmd.contains("toggle_world_datapack_for_state("));
    // Reading takes none of these guards, so it must stay a pure read:
    // any repair of an old or half-toggled pack belongs to the toggle.
    for reader in ["fn list_world_datapacks_in_root(", "fn read_datapack_entry(", "impl DirManifests {"] {
        let (_, body) = source.split_once(reader).unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let body = crate::storage::executable_source(body);
        for write in ["rename(", "fs::write(", "remove_file(", "remove_dir", "create_dir", "OpenOptions"] {
            assert!(!body.contains(write), "{reader} must not call {write}");
        }
    }
}

#[test]
fn a4_same_root_blocks_world_backup_before_creating_the_output_directory() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Existing");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"owned world bytes").unwrap();
    let instance_id = Some(fixture.instance.id.as_str());
    let (root, _) = game_root(&fixture.state, &fixture.instance.version_id, instance_id).unwrap();
    assert_eq!(
        stopped_game_root(&fixture.state, &root, instance_id).unwrap(),
        fixture.game.canonicalize().unwrap()
    );
    fixture.mark_running();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::task::spawn_blocking(move || {
                let output_parent = fixture.root().join("export");
                let output = output_parent.join("world.zip");
                let result = stopped_game_root(
                    &fixture.state,
                    &root,
                    Some(&fixture.instance.id),
                )
                .and_then(|root| backup_world_inner(&fixture.state, &root, "Existing", &output));
                let error = result.err().expect("same-root world backup must stop before writing");
                assert_eq!(crate::errors::expected(error).code, "instance.running");
                assert!(!output_parent.exists());
                assert_eq!(fs::read(world.join("level.dat")).unwrap(), b"owned world bytes");
            })
            .await
            .unwrap()
        });
}

#[test]
fn level_metadata_bounds_ignored_nbt_before_deserialization() {
    let fixture = root();
    let path = fixture.join("level.dat");
    let header = b"\x0a\0\0\x0a\0\x04Data";
    for depth in [64, 65] {
        let mut nbt = header.to_vec();
        for _ in 2..depth {
            nbt.extend_from_slice(b"\x0a\0\x01X");
        }
        nbt.resize(nbt.len() + depth, 0);
        fs::write(&path, &nbt).unwrap();
        assert_eq!(read_level(&path).is_ok(), depth == 64, "depth {depth}");

        let mut large = header.to_vec();
        large.extend_from_slice(b"\x07\0\x01Y");
        large.extend_from_slice(&(MAX_NBT_TAGS as u32).to_be_bytes());
        large.resize(large.len() + MAX_NBT_TAGS, 0);
        large.extend_from_slice(&nbt[header.len()..]);
        fs::write(&path, large).unwrap();
        assert_eq!(read_level(&path).is_ok(), depth == 64, "large, depth {depth}");
    }

    for count in [0u32, 1] {
        let mut nbt = header.to_vec();
        nbt.extend_from_slice(b"\x09\0\x01X\0");
        nbt.extend_from_slice(&count.to_be_bytes());
        nbt.extend_from_slice(&[0, 0]);
        fs::write(&path, nbt).unwrap();
        assert_eq!(read_level(&path).is_ok(), count == 0, "TAG_End list of {count}");
    }
    let mut nbt = header.to_vec();
    nbt.extend_from_slice(b"\x09\0\x01X\x01");
    nbt.extend_from_slice(&(MAX_NBT_TAGS as u32).to_be_bytes());
    nbt.resize(nbt.len() + MAX_NBT_TAGS + 2, 0);
    fs::write(&path, nbt).unwrap();
    assert!(read_level(&path).is_err());
    fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn gzip_world_metadata_is_read_without_changing_original() {
    let root = root();
    let path = root.join("level.dat");
    let data = std::collections::HashMap::from([(
        "Data".to_string(),
        fastnbt::Value::Compound(std::collections::HashMap::from([
            (
                "LevelName".into(),
                fastnbt::Value::String("测试世界".into()),
            ),
            ("LastPlayed".into(), fastnbt::Value::Long(1234)),
            ("hardcore".into(), fastnbt::Value::Byte(1)),
            ("GameType".into(), fastnbt::Value::Int(0)),
        ])),
    )]);
    let nbt = fastnbt::to_bytes(&data).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&nbt).unwrap();
    let bytes = encoder.finish().unwrap();
    fs::write(&path, &bytes).unwrap();
    let level = read_level(&path).unwrap();
    assert_eq!(level.name, "测试世界");
    assert_eq!(level.hardcore, Some(1));
    assert_eq!(fs::read(path).unwrap(), bytes);
}
#[test]
fn unsupported_names_do_not_hide_worlds_or_screenshots() {
    let fixture = crate::state::SameRootFixture::new();
    let saves = fixture.game.join("saves");
    let screenshots = fixture.game.join("screenshots");
    let unsupported = "界".repeat(54);
    fs::create_dir_all(saves.join(&unsupported)).unwrap();
    fs::create_dir_all(saves.join("Existing")).unwrap();
    fs::write(saves.join("Existing/level.dat"), b"corrupt").unwrap();
    fs::create_dir_all(&screenshots).unwrap();
    fs::write(screenshots.join(format!("{unsupported}.png")), b"png").unwrap();
    fs::write(screenshots.join("normal.png"), b"png").unwrap();

    let worlds = tokio::runtime::Runtime::new().unwrap().block_on(list_worlds_for_state(
        &Arc::new(fixture.state), fixture.instance.version_id, Some(fixture.instance.id),
    )).unwrap();
    assert_eq!(worlds.len(), 1);
    assert_eq!(worlds[0].folder_name, "Existing");
    let shots = list_screenshots_in_root(&screenshots).unwrap();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].file_name, "normal.png");
}

#[test]
fn world_limits_exempt_only_the_root_backup_manifest_outside_the_world() {
    let fixture = root();
    let path = fixture.join("backup.zip");
    let manifest = br#"{"formatVersion":1,"worldFolder":"World","files":[]}"#;
    write_zip_file(&path, &[("World/level.dat", b"nbt"), (WORLD_MANIFEST, manifest)]);
    assert_eq!(inspect_world_archive_limits(&path, 1, 3).unwrap(), "World/");
    assert!(inspect_world_archive_limits(&path, 1, 2).is_err());
    for (level, extra) in [
        ("World/level.dat", "other.json"),
        ("World/level.dat", "World/launcher-world-backup.json"),
        ("level.dat", WORLD_MANIFEST),
    ] {
        write_zip_file(&path, &[(level, b"nbt"), (extra, manifest)]);
        assert!(inspect_world_archive_limits(&path, 1, MAX_WORLD_BYTES).is_err(), "{extra}");
        assert!(inspect_world_archive_limits(&path, 2, 3).is_err(), "{extra}");
    }
    fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn world_zip_end_records_are_refused_before_opening() {
    let forged = |entries: u64, directory_size: u64| {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PK\x06\x06");
        bytes.extend_from_slice(&44u64.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(b"PK\x06\x07");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"PK\x05\x06");
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    };
    let fixture = root();
    let huge_entries = fixture.join("huge-entries.zip");
    fs::write(&huge_entries, forged(1_000_000, 0)).unwrap();
    assert_eq!(
        inspect_world_archive_limits(&huge_entries, MAX_WORLD_FILES, MAX_WORLD_BYTES)
            .unwrap_err(),
        "ZIP 条目超过 100000 个"
    );
    let directory_past_end = fixture.join("directory-past-end.zip");
    fs::write(&directory_past_end, forged(0, 1_000_000)).unwrap();
    assert_eq!(
        inspect_world_archive_limits(
            &directory_past_end,
            MAX_WORLD_FILES,
            MAX_WORLD_BYTES,
        )
        .unwrap_err(),
        "文件不是有效 ZIP 压缩包"
    );
    fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn world_zip_traversal_is_rejected_before_any_extraction() {
    let root = root();
    for name in [
        "../level.dat",
        "world/../../level.dat",
        "C:/level.dat",
        "world/CON.txt",
    ] {
        let path = root.join("bad.zip");
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"nbt").unwrap();
        zip.finish().unwrap();
        assert!(inspect_world_archive(&path).is_err(), "{name}");
    }
}

#[test]
fn world_zip_with_a_suspicious_compression_ratio_is_refused() {
    let fixture = root();
    let path = fixture.join("bomb.zip");
    let zeros = vec![0u8; 16 * 1024 * 1024];
    let file = fs::File::create(&path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options =
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for name in ["World/level.dat", "World/region/r.0.0.mca"] {
        zip.start_file(name, options).unwrap();
        zip.write_all(&zeros).unwrap();
    }
    zip.finish().unwrap();
    let mut archive = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    {
        let entry = archive.by_index(0).unwrap();
        assert!(
            entry.size() / entry.compressed_size() > 1000,
            "fixture precondition: deflated zeros exceed 1000:1"
        );
    }
    assert_eq!(
        inspect_world_archive(&path).unwrap_err(),
        "ZIP 压缩比例异常，拒绝解压"
    );
    fs::remove_dir_all(fixture).unwrap();
}
#[test]
fn png_previews_reject_non_png_and_excessive_dimensions() {
    let root = root();
    let path = root.join("image.png");
    fs::write(&path, b"not a PNG").unwrap();
    assert_eq!(png_data(&path, 1024).unwrap_err(), SCREENSHOT_INVALID);
    assert_eq!(png_data(&path, 4).unwrap_err(), SCREENSHOT_TOO_LARGE);
    assert_eq!(expected(SCREENSHOT_INVALID).code, SCREENSHOT_INVALID);
    let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    bytes.extend(20000u32.to_be_bytes());
    bytes.extend(20000u32.to_be_bytes());
    fs::write(&path, bytes).unwrap();
    assert_eq!(png_data(&path, 1024).unwrap_err(), SCREENSHOT_TOO_LARGE);
}
#[test]
fn gzip_world_metadata_rejects_expansion_over_limit() {
    let root = root();
    let path = root.join("level.dat");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&vec![0u8; MAX_NBT_BYTES + 1]).unwrap();
    fs::write(&path, encoder.finish().unwrap()).unwrap();
    assert!(read_level(&path).err().unwrap().contains("解压超出"));
}

#[cfg(windows)]
#[test]
fn r4_world_backup_rejects_output_inside_source_using_the_granted_parent() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = root();
        let game = fixture.join("game");
        let world = game.join("SaVeS").join("Example");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"owned fixture").unwrap();
        let output = world.canonicalize().unwrap().join("Backup.zip");
        let state = LauncherState::test_fixture(
            fixture.join("profile"), crate::models::Persisted::default(), crate::storage::test_client()
        );
        let error = tokio::task::spawn_blocking(move || backup_world_inner(&state, &game, "Example", &output))
            .await.unwrap().err();
        let published = world.join("Backup.zip").exists();
        fs::remove_dir_all(&fixture).unwrap();
        assert!(!published, "archive was published inside the world");
        assert!(error.is_some_and(|error| error.contains("不能写入正在备份的世界目录")));
    });
}

#[test]
fn a_world_backup_stops_before_it_fills_the_drive() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = root();
        let game = fixture.join("game");
        let world = game.join("saves/Example");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"owned fixture").unwrap();
        // Content that does not get smaller.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let bytes: Vec<u8> = (0..20 * 1024 * 1024 / 8).flat_map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed.to_le_bytes()
        }).collect();
        fs::write(world.join("region.bin"), bytes).unwrap();
        let state = LauncherState::test_fixture(
            fixture.join("profile"), crate::models::Persisted::default(), crate::storage::test_client()
        );
        let folder = fixture.join("backups");
        let output = folder.join("Example.zip");
        let error = tokio::task::spawn_blocking(move || {
            crate::world_transfer::backup_world_using(&state, &game, "Example", &output, &|_| Some(10 * 1024 * 1024))
        }).await.unwrap().err().unwrap();
        let left = fs::read_dir(&folder).unwrap().count();
        fs::remove_dir_all(&fixture).unwrap();
        assert_eq!(left, 0, "no part of the archive stays");
        let shown = crate::errors::expected(error);
        assert_eq!((shown.code.as_str(), &shown.params["needed"]), ("backup.noSpace", &serde_json::json!(85)));
    });
}

#[test]
fn cancellation_during_a_copy_stops_before_the_next_chunk_or_publication() {
    struct CancelOnWrite<'a> {
        state: &'a LauncherState,
        id: &'a str,
        written: usize,
    }
    impl Write for CancelOnWrite<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.written += bytes.len();
            self.state.control.cancel(self.id);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let state = &fixture.state;
    for size in [1, 256 * 1024] {
        let id = state.control.begin("world-backup", "World", "Backup").unwrap();
        let mut writer = CancelOnWrite { state, id: &id, written: 0 };
        let result = copy_content(state, vec![0; size].as_slice(), &mut writer);
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
        assert_eq!(writer.written, size.min(128 * 1024));
        state.control.finish(&id, Some(crate::downloads::CANCELLED));
    }
}

#[test]
fn cancelled_world_import_removes_its_stage() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let path = fixture.root().join("world.zip");
    write_zip_file(&path, &[("World/level.dat", b"nbt")]);
    fs::create_dir_all(fixture.game.join("saves/Existing")).unwrap();
    let before = tree_snapshot(&fixture.game);
    let task = fixture.state.control.begin("world-import", "World", "Import").unwrap();
    fixture.state.control.cancel(&task);
    let result = import_world_inner(&fixture.state, &fixture.game, &path, None);
    assert_eq!(result.err().unwrap(), crate::downloads::CANCELLED);
    assert_eq!(tree_snapshot(&fixture.game), before);
}

#[test]
fn failed_world_import_cleans_up_after_extracting_level_data() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let path = fixture.root().join("world.zip");
    write_zip_file(&path, &[("World/level.dat", b"nbt"), ("World/region/data", b"region bytes")]);
    let mut zip = fs::read(&path).unwrap();
    let offset = zip.windows(12).position(|bytes| bytes == b"region bytes").unwrap();
    zip[offset] ^= 1;
    fs::write(&path, zip).unwrap();
    assert_eq!(inspect_world_archive(&path).unwrap(), "World/");
    fs::create_dir_all(fixture.game.join("saves/Existing")).unwrap();
    let before = tree_snapshot(&fixture.game);
    assert!(import_world_inner(&fixture.state, &fixture.game, &path, None).is_err());
    assert_eq!(tree_snapshot(&fixture.game), before);
}

#[test]
fn world_copy_fallback_removes_only_its_own_unfinished_save() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let stage = fixture.game.join("saves/.world-import-test");
    let target = fixture.game.join("saves/Imported");
    fs::create_dir_all(stage.join("region")).unwrap();
    fs::write(stage.join("level.dat"), b"nbt").unwrap();
    let region = stage.join("region/r.0.0.mca");
    fs::write(&region, b"original").unwrap();
    let files = crate::file_inventory::collect_files(&stage).unwrap();
    let blocked = fixture.game.join("blocked");
    fs::write(&blocked, b"no outside staging").unwrap();
    let copy = || copy_world_fallback(&fixture.state, &blocked, &stage, &target, &files);
    fs::write(&region, b"modified").unwrap();
    let unfinished = crate::staging::StagingDirectory::create(fixture.game.join("unfinished")).unwrap();
    assert!(copy_world_files(&fixture.state, &stage, unfinished.path(), &files).is_err());
    assert!(!unfinished.path().join("level.dat").exists());
    assert!(copy().is_err());
    assert!(!target.exists());
    assert!(stage.join("level.dat").is_file());

    fs::write(&region, b"original").unwrap();
    copy().unwrap();
    assert_eq!(crate::file_inventory::collect_files(&target).unwrap(), files);
    fs::write(target.join("level.dat"), b"owned by another import").unwrap();
    assert!(copy().is_err());
    assert_eq!(fs::read(target.join("level.dat")).unwrap(), b"owned by another import");
}

#[test]
fn world_backup_and_import_roundtrip_never_replace_original_world() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = root();
        let game = root.join("game");
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        let world = game.join("saves/Original");
        fs::create_dir_all(&world).unwrap();
        let nbt = fastnbt::to_bytes(&std::collections::HashMap::from([(
            "Data".to_string(),
            fastnbt::Value::Compound(std::collections::HashMap::from([(
                "LevelName".into(),
                fastnbt::Value::String("Roundtrip world".into()),
            )])),
        )]))
        .unwrap();
        fs::write(world.join("level.dat"), &nbt).unwrap();
        fs::write(world.join("fixture.txt"), b"world bytes").unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            data,
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        ));
        let copy = state.clone();
        let game_copy = game.clone();
        let output = root.join("world.zip");
        let output_copy = output.clone();
        let backup = tokio::task::spawn_blocking(move || {
            backup_world_inner(&copy, &game_copy, "Original", &output_copy)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(backup.files, 2);
        let copy = state.clone();
        let game_copy = game.clone();
        let imported = tokio::task::spawn_blocking(move || {
            import_world_inner(&copy, &game_copy, &output, Some("Imported".into()))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(imported.name, "Roundtrip world");
        assert_eq!(fs::read(world.join("level.dat")).unwrap(), nbt);
        assert_eq!(
            fs::read(game.join("saves/Imported/fixture.txt")).unwrap(),
            b"world bytes"
        );
    });
}

fn aurora_level() -> Vec<u8> {
    fastnbt::to_bytes(&std::collections::HashMap::from([(
        "Data".to_string(),
        fastnbt::Value::Compound(std::collections::HashMap::from([(
            "LevelName".into(), fastnbt::Value::String("Aurora".into()),
        )])),
    )])).unwrap()
}

#[test]
fn aurora_world_backup_round_trips_highly_compressible_files() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = root();
        let game = root.join("game");
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        let world = game.join("saves/Zeros");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), aurora_level()).unwrap();
        fs::write(world.join("region.bin"), vec![0u8; 4 * 1024 * 1024]).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            data,
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        ));
        let copy = state.clone();
        let game_copy = game.clone();
        let output = root.join("zeros.zip");
        let output_copy = output.clone();
        let backup = tokio::task::spawn_blocking(move || {
            backup_world_inner(&copy, &game_copy, "Zeros", &output_copy)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(backup.files, 2);
        let mut archive = ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        let entry = archive.by_name("Zeros/region.bin").unwrap();
        assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
        drop(entry);
        drop(archive);
        let copy = state.clone();
        let game_copy = game.clone();
        tokio::task::spawn_blocking(move || {
            import_world_inner(&copy, &game_copy, &output, Some("Aurora".into()))
        }).await.unwrap().unwrap();
        assert_eq!(fs::read(game.join("saves/Aurora/region.bin")).unwrap(), vec![0u8; 4 * 1024 * 1024]);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    });
}

#[test]
fn aurora_world_import_refuses_hidden_staging_names() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let archive = fixture.root().join("Aurora.zip");
    write_zip_file(&archive, &[(".world-import-Aurora/level.dat", &aurora_level())]);
    for name in [None, Some(".world-import-Aurora".into())] {
        let error = import_world_inner(&fixture.state, &fixture.game, &archive, name).err().unwrap();
        assert_eq!(crate::errors::expected(error).code, "world.reservedName");
        assert!(!fixture.game.join("saves/.world-import-Aurora").exists());
    }
}

#[test]
fn failed_world_backup_removes_its_part_file() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Existing");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"owned world bytes").unwrap();
    fs::write(world.join("region.bin"), vec![0u8; 32 * 1024 * 1024]).unwrap();
    let task = fixture
        .state
        .control
        .begin("world-backup", "Existing", "Backup")
        .unwrap();
    let output = fixture.root().join("backup.zip");
    let parent = fixture.root().to_owned();
    let result = std::thread::scope(|scope| {
        let state = &fixture.state;
        let task = task.as_str();
        let cancel = scope.spawn(move || {
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let part = fs::read_dir(&parent).ok().is_some_and(|entries| {
                    entries.flatten().any(|entry| {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        name.starts_with(".world-backup-") && name.ends_with(".part")
                    })
                });
                if part {
                    state.control.cancel(task);
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            false
        });
        let result = backup_world_inner(&fixture.state, &fixture.game, "Existing", &output);
        assert!(cancel.join().unwrap(), "backup created no temporary part file to cancel");
        result
    });
    assert!(result.is_err(), "the cancelled backup must fail");
    let parts = fs::read_dir(fixture.root())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".world-backup-") && name.ends_with(".part"))
        .collect::<Vec<_>>();
    assert!(parts.is_empty(), "refused backup left {parts:?}");
    assert!(!output.exists());
}

const FIXTURE_PNG: &[u8] = include_bytes!("../../../tests/fixtures/skin64.png");
const STEVE_ENTRY: &str = "assets/minecraft/textures/entity/player/wide/steve.png";
const ALEX_ENTRY: &str = "assets/minecraft/textures/entity/player/slim/alex.png";

struct SkinFixture {
    state: Arc<LauncherState>,
    client_url: String,
    jar_path: PathBuf,
    jar_bytes: Vec<u8>,
}

fn skin_fixture(steve: Option<&[u8]>, alex: Option<&[u8]>) -> SkinFixture {
    use sha1::{Digest as _, Sha1};

    let root = root();
    let game = root.join("game");
    let data = root.join("data");
    let version_directory = game.join("versions/1.20.1");
    fs::create_dir_all(&version_directory).unwrap();
    fs::create_dir_all(&data).unwrap();

    let jar_path = version_directory.join("1.20.1.jar");
    let mut jar = ZipWriter::new(fs::File::create(&jar_path).unwrap());
    for (name, bytes) in [(STEVE_ENTRY, steve), (ALEX_ENTRY, alex)] {
        if let Some(bytes) = bytes {
            jar.start_file(name, SimpleFileOptions::default()).unwrap();
            jar.write_all(bytes).unwrap();
        }
    }
    jar.finish().unwrap();
    let jar_bytes = fs::read(&jar_path).unwrap();
    let jar_sha1 = format!("{:x}", Sha1::digest(&jar_bytes));
    let client_url = format!("https://piston-data.mojang.com/v1/objects/{jar_sha1}/client.jar");
    let metadata = json!({
        "id": "1.20.1",
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "libraries": [],
        "downloads": {
            "client": {
                "url": client_url,
                "sha1": jar_sha1,
                "size": jar_bytes.len()
            }
        }
    });
    let metadata_bytes = serde_json::to_vec_pretty(&metadata).unwrap();
    fs::write(version_directory.join("1.20.1.json"), &metadata_bytes).unwrap();

    let loader_directory = game.join("versions/fixture-loader");
    fs::create_dir_all(&loader_directory).unwrap();
    fs::write(
        loader_directory.join("fixture-loader.json"),
        serde_json::to_vec_pretty(&json!({
            "id": "fixture-loader",
            "inheritsFrom": "1.20.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [],
            "downloads": {"client": {"sha1": "untrusted-override"}}
        }))
        .unwrap(),
    )
    .unwrap();

    let metadata_sha1 = format!("{:x}", Sha1::digest(&metadata_bytes));
    let manifest = json!({
        "latest": {"release": "1.20.1", "snapshot": "1.20.1"},
        "versions": [{
            "id": "1.20.1",
            "type": "release",
            "url": format!("https://piston-meta.mojang.com/v1/packages/{metadata_sha1}/1.20.1.json"),
            "time": "2023-06-08T12:00:00+00:00",
            "releaseTime": "2023-06-12T12:00:00+00:00",
            "sha1": metadata_sha1,
            "complianceLevel": 1
        }]
    });
    fs::write(
        data.join("version-manifest-mojang.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let state = Arc::new(LauncherState::test_fixture(
        data,
        crate::models::Persisted {
            config: crate::models::Config {
                game_directory: game.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        },
        reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .timeout(std::time::Duration::from_millis(250))
            .build()
            .unwrap(),
    ));
    SkinFixture {
        state,
        client_url,
        jar_path,
        jar_bytes,
    }
}

fn assert_64x64_data_url(data_url: &str) {
    let encoded = data_url.strip_prefix("data:image/png;base64,").unwrap();
    let bytes = STANDARD.decode(encoded).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(&bytes[12..16], b"IHDR");
    assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 64);
    assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), 64);
}

#[test]
fn offline_client_skins_support_inheritance_latest_release_and_camel_case_dto() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let steve = load_default_skin(&fixture.state, "steve", Some("fixture-loader"))
            .await
            .unwrap();
        assert_eq!(steve.id, "steve");
        assert_eq!(steve.name, "Steve");
        assert_eq!(steve.model, "classic");
        assert_eq!(steve.source_version.as_deref(), Some("1.20.1"));
        assert_eq!(
            steve.source_url.as_deref(),
            Some(fixture.client_url.as_str())
        );
        assert!(steve.local_path.is_none());
        assert_64x64_data_url(steve.data_url.as_deref().unwrap());

        let alex = load_default_skin(&fixture.state, "alex", None)
            .await
            .unwrap();
        assert_eq!(alex.id, "alex");
        assert_eq!(alex.name, "Alex");
        assert_eq!(alex.model, "slim");
        assert_eq!(alex.source_version.as_deref(), Some("1.20.1"));
        assert_64x64_data_url(alex.data_url.as_deref().unwrap());
        let dto = serde_json::to_value(&alex).unwrap();
        for key in [
            "id",
            "name",
            "dataUrl",
            "model",
            "sourceVersion",
            "sourceUrl",
        ] {
            assert!(dto.get(key).is_some(), "missing {key}");
        }
        assert!(dto.get("data_url").is_none());
        assert_eq!(fs::read(&fixture.jar_path).unwrap(), fixture.jar_bytes);
    });
}

#[test]
fn client_skins_support_legacy_fallback_paths() {
    for (paths, entry_path, name) in [
        (
            STEVE_SKIN_PATHS,
            "assets/minecraft/textures/entity/steve.png",
            "Steve",
        ),
        (
            ALEX_SKIN_PATHS,
            "assets/minecraft/textures/entity/alex.png",
            "Alex",
        ),
    ] {
        let path = root().join("legacy-client.jar");
        let mut jar = ZipWriter::new(fs::File::create(&path).unwrap());
        jar.start_file(entry_path, SimpleFileOptions::default())
            .unwrap();
        jar.write_all(FIXTURE_PNG).unwrap();
        jar.finish().unwrap();
        assert_eq!(
            read_client_skin(fs::File::open(&path).unwrap(), paths, name).unwrap(),
            FIXTURE_PNG
        );
    }
}

#[test]
fn client_skins_reject_missing_entries_for_each_character() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (skin, steve, alex) in [
            ("steve", None, Some(FIXTURE_PNG)),
            ("alex", Some(FIXTURE_PNG), None),
        ] {
            let fixture = skin_fixture(steve, alex);
            let error = load_default_skin(&fixture.state, skin, Some("1.20.1"))
                .await
                .unwrap_err();
            assert!(error.contains("缺少") && error.contains("纹理"), "{error}");
        }
    });
}

#[test]
fn client_skins_reject_oversized_invalid_and_non_64x64_pngs() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let oversized = vec![0u8; 1024 * 1024 + 1];
        let mut wrong_dimensions = FIXTURE_PNG.to_vec();
        wrong_dimensions[16..20].copy_from_slice(&128u32.to_be_bytes());
        wrong_dimensions[20..24].copy_from_slice(&128u32.to_be_bytes());
        for (bytes, expected) in [
            (oversized.as_slice(), "超出"),
            (b"not a PNG".as_slice(), "PNG"),
            (wrong_dimensions.as_slice(), "64x64"),
        ] {
            let fixture = skin_fixture(Some(bytes), Some(FIXTURE_PNG));
            let error = load_default_skin(&fixture.state, "steve", Some("1.20.1"))
                .await
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    });
}

#[test]
fn cached_client_skins_do_not_change_previous_task_history() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let cancelled = fixture
            .state
            .control
            .begin("install", "cancelled", "Cancelled").unwrap();
        fixture.state.control.cancel(&cancelled);
        assert!(fixture.state.control.checkpoint().await.is_err());
        fixture.state.control.finish(&cancelled, Some("cancelled"));

        for skin in ["steve", "alex", "steve"] {
            let result = load_default_skin(&fixture.state, skin, Some("1.20.1"))
                .await
                .unwrap();
            assert_64x64_data_url(result.data_url.as_deref().unwrap());
        }
        let error = load_default_skin(&fixture.state, "steve", Some("../invalid"))
            .await
            .unwrap_err();
        assert!(error.contains("无效"), "{error}");
        let jobs = fixture.state.control.list();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "cancelled");
        assert!(fixture.state.operation.try_lock().is_ok());
    });
}

#[test]
fn a_complete_version_previews_skins_from_its_own_client() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let versions = fixture.jar_path.parent().unwrap().parent().unwrap().to_owned();
        let folder = versions.join("My Fabric");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("My Fabric.json"), json!({
            "id": "My Fabric", "clientVersion": "1.20.1", "libraries": [],
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "arguments": { "game": ["--username", "${auth_player_name}"] }
        }).to_string()).unwrap();
        // Only the complete version has the client; there is no network.
        fs::rename(&fixture.jar_path, folder.join("My Fabric.jar")).unwrap();
        let steve = load_default_skin(&fixture.state, "steve", Some("My Fabric")).await.unwrap();
        assert_eq!(steve.source_version.as_deref(), Some("1.20.1"));
        assert_64x64_data_url(steve.data_url.as_deref().unwrap());
    });
}

#[test]
fn default_skin_resolves_from_verified_cache_while_foreground_cancel_is_set() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let guard = fixture.state.operation.lock().await;
        let active = fixture.state.control.begin("install", "active", "Active").unwrap();
        fixture.state.control.cancel(&active);
        let value = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            load_default_skin(&fixture.state, "steve", Some("1.20.1")),
        )
        .await
        .expect("cached passive preview should not wait for foreground operation lock")
        .unwrap();
        assert_64x64_data_url(value.data_url.as_deref().unwrap());
        assert!(fixture.state.control.checkpoint().await.is_err());
        assert_eq!(fixture.state.control.list().len(), 1);
        drop(guard);
        fixture.state.control.finish(&active, Some("cancelled"));
    });
}

#[test]
fn concurrent_default_skin_requests_do_not_enroll_background_work_in_foreground_queue() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let (steve, alex) = futures_util::future::join(
            load_default_skin(&fixture.state, "steve", Some("1.20.1")),
            load_default_skin(&fixture.state, "alex", Some("1.20.1")),
        )
        .await;
        assert_64x64_data_url(steve.unwrap().data_url.as_deref().unwrap());
        assert_64x64_data_url(alex.unwrap().data_url.as_deref().unwrap());
        assert_eq!(
            fixture.state.control.list().len(),
            0,
            "passive preview cannot create or replace a cancellable foreground download"
        );
    });
}

#[test]
fn preview_uses_a_verified_private_client_when_the_public_jar_is_modified() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = LauncherState::test_fixture(
            directory.path().to_owned(), crate::models::Persisted::default(), reqwest::Client::new(),
        );
        let folder = directory.path().join("game/versions/Pack");
        fs::create_dir_all(folder.join(".voxelight-client")).unwrap();
        let installed = crate::verified_downloads::Download {
            path: folder.join("Pack.jar"),
            url: "https://piston-data.mojang.com/client.jar".into(),
            sha1: format!("{:x}", sha1::Sha1::digest(b"original")),
            size: Some(8),
        };
        let cached = crate::verified_downloads::Download {
            path: directory.path().join("preview-cache/clients/client.jar"),
            ..installed.clone()
        };
        fs::write(&installed.path, b"modified").unwrap();
        let private = folder.join(".voxelight-client/Pack.jar");
        fs::write(&private, b"original").unwrap();
        let offline = || async { Err("offline".into()) };
        let mut file = preview_client_file(&state, &installed, &cached, offline()).await.unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"original");
        assert_eq!(fs::read(&installed.path).unwrap(), b"modified");
        drop(file);
        fs::write(private, b"tampered").unwrap();
        assert_eq!(preview_client_file(&state, &installed, &cached, offline()).await.unwrap_err(), "offline");
    });
}

#[test]
fn aurora_preview_fetch_reclaims_only_expired_preview_archives() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let bytes = fixture.jar_bytes;
        fs::remove_file(&fixture.jar_path).unwrap();
        let digest = format!("{:x}", sha1::Sha1::digest(&bytes));
        let installed = crate::verified_downloads::Download {
            path: fixture.jar_path, url: fixture.client_url, sha1: digest.clone(), size: Some(bytes.len() as u64),
        };
        let preview = fixture.state.data_dir.join("preview-cache/clients");
        fs::create_dir_all(&preview).unwrap();
        let old = preview.join(format!("{}.jar", "a".repeat(40)));
        let other = preview.join("Aurora.jar");
        let oversized = preview.join(format!("{}.jar", "b".repeat(40)));
        fs::File::create(&oversized).unwrap().set_len(256 * 1024 * 1024).unwrap();
        for path in [&old, &other] {
            fs::File::create(path).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        }
        let cached = crate::verified_downloads::Download { path: preview.join(format!("{digest}.jar")), ..installed.clone() };
        preview_client_file(&fixture.state, &installed, &cached, async {
            fs::write(&cached.path, &bytes).unwrap();
            Ok(())
        }).await.unwrap();
        assert!(other.exists() && cached.path.exists());
        assert!(!old.exists());
        assert!(!oversized.exists());
    });
}

#[test]
fn concurrent_preview_misses_fill_once_and_keep_game_cache_untouched() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let bytes = fixture.jar_bytes;
        fs::remove_file(&fixture.jar_path).unwrap();
        let digest = format!("{:x}", sha1::Sha1::digest(&bytes));
        let installed = crate::verified_downloads::Download {
            path: fixture.jar_path,
            url: fixture.client_url,
            sha1: digest.clone(),
            size: Some(bytes.len() as u64),
        };
        let preview = fixture.state.data_dir.join("preview-cache/clients");
        fs::create_dir_all(&preview).unwrap();
        let cached = crate::verified_downloads::Download {
            path: preview.join(format!("{digest}.jar")),
            ..installed.clone()
        };
        let requests = AtomicUsize::new(0);
        let fill = || async {
            requests.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            tokio::fs::write(&cached.path, &bytes).await.unwrap();
            Ok(())
        };
        let (first, second) = futures_util::future::join(
            preview_client_file(&fixture.state, &installed, &cached, fill()),
            preview_client_file(&fixture.state, &installed, &cached, fill()),
        )
        .await;
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        assert_eq!(
            read_client_skin(first.unwrap(), STEVE_SKIN_PATHS, "Steve").unwrap(),
            FIXTURE_PNG
        );
        assert_eq!(
            read_client_skin(second.unwrap(), ALEX_SKIN_PATHS, "Alex").unwrap(),
            FIXTURE_PNG
        );
        assert!(!installed.path.exists());
        assert_eq!(fs::read(&cached.path).unwrap(), bytes);
    });
}

#[test]
fn preview_extracts_verified_bytes_even_if_installed_path_is_replaced() {
    let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
    let mut same_length_corrupt = fixture.jar_bytes.clone();
    same_length_corrupt[0] ^= 1;
    let installed = crate::verified_downloads::Download {
        path: fixture.jar_path,
        url: fixture.client_url,
        sha1: format!("{:x}", sha1::Sha1::digest(&fixture.jar_bytes)),
        size: Some(fixture.jar_bytes.len() as u64),
    };
    let verified = open_verified_client(&installed).unwrap().unwrap();
    let replacement = installed.path.with_extension("backup-preview-fixture");
    fs::rename(&installed.path, &replacement).unwrap();
    fs::write(&installed.path, &same_length_corrupt).unwrap();
    assert!(open_verified_client(&installed).unwrap().is_none());
    assert_eq!(
        read_client_skin(verified, STEVE_SKIN_PATHS, "Steve").unwrap(),
        FIXTURE_PNG
    );
}

#[test]
fn default_skin_rejects_unknown_ids() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        for id in ["mhf", "lumen"] {
            let error = load_default_skin(&fixture.state, id, None)
                .await
                .unwrap_err();
            assert!(
                !error.contains("lumen") && error.contains("steve") && error.contains("alex")
            );
        }
    });
}

fn write_zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn local_import_existing_file_reports_its_name() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let source = fixture.root().join("Aurora.jar");
    write_zip_file(&source, &[("fabric.mod.json", b"{}")]);
    let paths = [source.to_string_lossy().into_owned()];
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    fs::create_dir_all(fixture.game.join("mods")).unwrap();
    fs::write(fixture.game.join("mods/Aurora.jar"), b"existing").unwrap();
    for error in [
        expected(plan_local_imports(&fixture.game, &paths, "mod").err().unwrap()),
        copy_local_imports(&fixture.state, plan).err().unwrap(),
    ] {
        assert_eq!(error.code, "resource.alreadyExists");
        assert_eq!(error.params["file"], "Aurora.jar");
    }
}

#[test]
fn dropped_files_go_to_the_folder_of_what_they_are() {
    let fixture = crate::state::SameRootFixture::new();
    let files = fixture.root().join("dropped");
    fs::create_dir_all(&files).unwrap();
    let make = |name: &str, entries: &[(&str, &[u8])]| {
        let path = files.join(name);
        write_zip_file(&path, entries);
        path.to_string_lossy().into_owned()
    };
    let paths = [
        make("mod.jar", &[("fabric.mod.json", b"{}")]),
        make("shader.zip", &[("shaders/final.fsh", b"x"), ("pack.mcmeta", b"{}")]),
        make("pack.zip", &[("pack.mcmeta", b"{}"), ("assets/minecraft/shaders/core/a.fsh", b"x")]),
    ];
    let plan = plan_local_imports(&fixture.game, &paths, "auto").unwrap();
    let folders: Vec<_> = plan.iter().map(|item| item.destination.strip_prefix(&fixture.game).unwrap().to_owned()).collect();
    assert_eq!(folders, [Path::new("mods/mod.jar"), Path::new("shaderpacks/shader.zip"), Path::new("resourcepacks/pack.zip")]);

    let unknown = make("world.zip", &[("World/level.dat", b"x")]);
    let error = expected(plan_local_imports(&fixture.game, &[paths[0].clone(), unknown], "auto").err().unwrap());
    assert_eq!((error.code.as_str(), &error.params["file"]), ("resource.typeUnknown", &json!("world.zip")));
    let broken = files.join("broken.jar");
    fs::write(&broken, b"not a zip").unwrap();
    let error = expected(plan_local_imports(&fixture.game, &[broken.to_string_lossy().into_owned()], "mod").err().unwrap());
    assert_eq!((error.code.as_str(), &error.params["file"]), ("resource.fileInvalid", &json!("broken.jar")));
    assert!(plan_local_imports(&fixture.game, &[paths[2].clone()], "mod").is_err());
    assert!(!fixture.game.join("mods").exists(), "planning writes nothing");
}

#[test]
fn local_import_failure_leaves_no_part_of_the_batch() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let paths = ["first.jar", "later.jar"].map(|name| {
        let path = fixture.root().join(name);
        write_zip_file(&path, &[("fabric.mod.json", b"{}")]);
        path.to_string_lossy().into_owned()
    });
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    fs::remove_file(&paths[1]).unwrap();
    assert!(copy_local_imports(&fixture.state, plan).is_err());
    assert!(tree_snapshot(&fixture.game.join("mods")).is_empty());
}

#[cfg(windows)]
#[test]
fn aurora_import_keeps_a_replacement_during_rollback_retry() {
    use crate::storage::ON_SHARING_VIOLATION;
    use std::os::windows::fs::OpenOptionsExt;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Survival");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"world").unwrap();
    let plan = ["Aurora.zip", "Night.zip"].map(|name| {
        let source = fixture.root().join(name);
        fs::write(&source, b"pack").unwrap();
        LocalImport { source, destination: world.join("datapacks").join(name), name: name.into(), size: 4 }
    });
    fs::write(&plan[1].destination, b"collision").unwrap();
    crate::local_import::PUBLISHED.set(Some(Box::new(|path| {
        let first = path.to_owned();
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
        ON_SHARING_VIOLATION.set(Some(Box::new(move || {
            drop(held);
            fs::remove_file(&first).unwrap();
            fs::write(first, b"replacement").unwrap();
        })));
    })));
    let result = import_verified_files(&fixture.state, &plan, "datapack", |_| DATAPACK_EXISTS.into(), |_, _| Ok(()));
    assert!(ON_SHARING_VIOLATION.take().is_none());
    assert_eq!(fs::read(&plan[0].destination).unwrap(), b"replacement");
    assert_eq!(result.unwrap_err(), (DATAPACK_EXISTS.into(), vec!["Aurora.zip".into()]));
}

#[test]
fn aurora_import_reports_unverifiable_files_left_after_a_conflict() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Survival");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"world").unwrap();
    let plan = ["Aurora.zip", "Night.zip"].map(|name| {
        let source = fixture.root().join(name);
        fs::write(&source, b"pack").unwrap();
        LocalImport { source, destination: world.join("datapacks").join(name), name: name.into(), size: 4 }
    });
    let result = import_verified_files(&fixture.state, &plan, "datapack", |_| DATAPACK_EXISTS.into(), |item, temp| {
        if item.name == "Aurora.zip" {
            fs::write(temp, b"external").unwrap();
        } else {
            fs::write(&item.destination, b"collision").unwrap();
        }
        Ok(())
    });
    assert_eq!(fs::read(&plan[0].destination).unwrap(), b"external");
    assert_eq!(result.unwrap_err(), (DATAPACK_EXISTS.into(), vec!["Aurora.zip".into()]));
}

#[test]
fn local_import_publication_conflict_keeps_only_the_racing_file() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let paths = ["first.jar", "later.jar"].map(|name| {
        let path = fixture.root().join(name);
        write_zip_file(&path, &[("fabric.mod.json", b"{}")]);
        path.to_string_lossy().into_owned()
    });
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    let mods = fixture.game.join("mods");
    fs::create_dir_all(&mods).unwrap();
    fs::write(mods.join("later.jar"), b"existing").unwrap();
    let before = tree_snapshot(&mods);
    let error = copy_local_imports(&fixture.state, plan).err().unwrap();
    assert_eq!(error.code, "resource.alreadyExists");
    assert_eq!(tree_snapshot(&mods), before);
    fs::remove_file(mods.join("later.jar")).unwrap();
    let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
    assert_eq!(copy_local_imports(&fixture.state, plan).unwrap().len(), 2);
}

#[test]
fn mixed_import_preserves_the_selected_zip_category() {
    let fixture = crate::state::SameRootFixture::new();
    let paths = ["mod.jar", "pack.zip"].map(|name| {
        let path = fixture.root().join(name);
        write_zip_file(&path, &[("pack.mcmeta", b"{}")]);
        path.to_string_lossy().into_owned()
    });
    for (kind, folder) in [("shader", "shaderpacks"), ("mod", "resourcepacks")] {
        let plan = plan_local_imports(&fixture.game, &paths, kind).unwrap();
        assert_eq!(plan[0].destination, fixture.game.join("mods/mod.jar"));
        assert_eq!(plan[1].destination, fixture.game.join(folder).join("pack.zip"));
    }
}

#[test]
fn local_import_cleans_temps_on_last_check_and_never_overwrites_a_racing_file() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let state = &fixture.state;
    let source = fixture.root().join("source.jar");
    let mods = fixture.game.join("mods");
    let target = mods.join("target.jar");
    write_zip_file(&source, &[("example", b"data")]);
    let import = |destination: &Path, inspect: &dyn Fn(&Path)| {
        let plan = [LocalImport {
            source: source.clone(),
            destination: destination.into(),
            name: destination.file_name().unwrap().to_string_lossy().into_owned(),
            size: fs::metadata(&source).unwrap().len(),
        }];
        import_verified_files(state, &plan, "resource", |_| "exists".into(), |_, path| {
            inspect(path);
            Ok(())
        }).map_err(|(error, _)| error)
    };
    let id = state.control.begin("local-resource-import", "World", "Import").unwrap();
    let cancelled = import(&target, &|temp| {
        assert_eq!(fs::read(temp).unwrap(), fs::read(&source).unwrap());
        assert!(!target.exists());
        state.control.cancel(&id);
    });
    assert_eq!(cancelled.unwrap_err(), crate::downloads::CANCELLED);
    state.control.finish(&id, Some(crate::downloads::CANCELLED));
    assert_eq!(crate::parts::file_count(&mods), 0);

    let conflict = import(&target, &|_| {
        fs::write(&target, b"existing").unwrap();
    });
    assert_eq!(conflict.unwrap_err(), "exists");
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    assert_eq!(crate::parts::file_count(&mods), 1);

    let id = state.control.begin("local-resource-import", "World", "Import").unwrap();
    let published = mods.join("published.jar");
    import(&published, &|_| {}).unwrap();
    state.control.cancel(&id);
    state.control.finish(&id, None);
    assert_eq!(state.control.list().into_iter().find(|job| job.id == id).unwrap().status, "completed");
    assert_eq!(fs::read(published).unwrap(), fs::read(source).unwrap());
}

#[test]
fn datapack_import_allows_another_instance_to_toggle_but_waits_on_the_same_game() {
    use crate::datapacks::{import_world_datapacks_for_state, toggle_world_datapack_for_state};
    use std::time::Duration;
    use tokio::time::timeout;

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = crate::state::SameRootFixture::new();
        let other = fixture.game.with_file_name("Other");
        let packs = |game: &Path| game.join("saves/World/datapacks");
        for game in [&fixture.game, &other] {
            fs::create_dir_all(packs(game)).unwrap();
            fs::write(game.join("saves/World/level.dat"), b"level").unwrap();
            write_zip_file(&packs(game).join("Existing.zip"), &[("pack.mcmeta", br#"{"pack":{}}"#)]);
        }
        let source = fixture.root().join("Incoming.zip");
        write_zip_file(&source, &[("pack.mcmeta", br#"{"pack":{}}"#)]);
        let state = Arc::new(fixture.state);
        state.update(|data| {
            let mut instance = fixture.instance.clone();
            instance.id = "alias".into();
            data.instances.push(instance.clone());
            instance.id = "other".into();
            instance.game_directory = other.display().to_string();
            data.instances.push(instance);
            Ok(())
        }).unwrap();
        let (reached, staged) = tokio::sync::oneshot::channel();
        let (resume, waiting) = std::sync::mpsc::channel();
        crate::test_points::hook(&source, "datapack-verified", move || {
            reached.send(()).unwrap();
            waiting.recv_timeout(Duration::from_secs(20)).unwrap();
        });
        let worker = state.clone();
        let version = fixture.instance.version_id.clone();
        let id = fixture.instance.id.clone();
        let input = source.display().to_string();
        let import = tokio::spawn(async move {
            import_world_datapacks_for_state(
                &worker, version, Some(id), "World".into(), vec![input],
            ).await
        });
        timeout(Duration::from_secs(10), staged).await.unwrap().unwrap();
        let task = state.control.list().into_iter().find(|task| task.status == "running").unwrap();
        state.control.set_paused(&task.id, true);
        let toggle = |id: &str| toggle_world_datapack_for_state(
            &state, fixture.instance.version_id.clone(), Some(id.into()), "World".into(), "Existing.zip".into(),
        );
        let mut same = Box::pin(toggle("alias"));
        let blocked = timeout(Duration::from_millis(100), &mut same).await.is_err();
        let queued = state.control.enqueue("resource", "other", "Queued").unwrap();
        let next = || state.control.wait_for_turn(&state.operation, &queued);
        let reserved = timeout(Duration::from_millis(100), next()).await.is_err();
        let independent = timeout(Duration::from_secs(3), toggle("other")).await;
        state.control.cancel(&task.id);
        resume.send(()).unwrap();
        let result = import.await.unwrap();
        assert!(!independent.expect("a separate game directory must be usable during ZIP staging").unwrap().enabled);
        assert!(packs(&other).join("Existing.zip.disabled").is_file());
        assert!(blocked, "a second ID for the importing directory must wait");
        assert!(!timeout(Duration::from_secs(3), same).await.unwrap().unwrap().enabled);
        assert_eq!(result.unwrap_err().code, "download.cancelled");
        assert_eq!(crate::parts::file_count(packs(&fixture.game)), 1);
        assert!(packs(&fixture.game).join("Existing.zip.disabled").is_file());
        assert!(reserved, "the next download must not inherit this import's cancellation");
        {
            let _operation = timeout(Duration::from_secs(3), next()).await.unwrap().unwrap();
            assert!(state.control.activate(&queued));
            state.control.task_cancellation().check().unwrap();
            state.control.finish(&queued, None);
        }
        assert!(state.control.is_idle());
        let retried = import_world_datapacks_for_state(
            &state, fixture.instance.version_id.clone(), Some(fixture.instance.id.clone()),
            "World".into(), vec![source.display().to_string()],
        ).await.unwrap();
        assert_eq!(retried[0].file_name, "Incoming.zip");
        assert_eq!(fs::read(packs(&fixture.game).join("Incoming.zip")).unwrap(), fs::read(source).unwrap());
    });
}

#[test]
fn datapack_import_rechecks_world_game_and_instance_before_publication() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for change in ["world", "replaced", "running", "reassigned", "restore"] {
        let fixture = crate::state::SameRootFixture::new();
        let world = fixture.game.join("saves/World");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"level").unwrap();
        let source = fixture.root().join("Incoming.zip");
        write_zip_file(&source, &[("pack.mcmeta", br#"{"pack":{}}"#)]);
        let state = Arc::new(fixture.state);
        let active = state.clone();
        let game = fixture.game.clone();
        let id = fixture.instance.id.clone();
        crate::test_points::hook(&source, "datapack-verified", move || match change {
            "world" => fs::remove_file(game.join("saves/World/level.dat")).unwrap(),
            "replaced" => fs::write(game.join("saves/World/level.dat"), b"new level").unwrap(),
            "running" => active.games.fixture_running_directory(&game, Some("other")),
            "restore" => {
                let recovery = crate::instance_guards::backup_folder(&active, &id).unwrap();
                fs::create_dir_all(&recovery).unwrap();
                fs::write(recovery.join(crate::instance_guards::RESTORE_INTENT), b"pending").unwrap();
            }
            _ => active.update(|data| {
                data.instances[0].game_directory = game.with_file_name("Other").display().to_string();
                Ok(())
            }).unwrap(),
        });
        let result = runtime.block_on(crate::datapacks::import_world_datapacks_for_state(
            &state, fixture.instance.version_id, Some(fixture.instance.id), "World".into(),
            vec![source.display().to_string()],
        ));
        let error = result.expect_err(change);
        match change {
            "running" => assert_eq!(error.code, "instance.running"),
            "restore" => assert_eq!(error.code, "instance.restorePending"),
            "reassigned" | "replaced" => assert_eq!(error.code, "storage.stateChanged"),
            _ => {}
        }
        assert_eq!(crate::parts::file_count(world.join("datapacks")), 0);
        assert!(!fixture.game.with_file_name("Other").exists());
        assert!(state.control.is_idle());
    }
}

#[test]
fn aurora_datapack_import_finishes_its_download_task_even_on_error() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Aurora");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();
    let path = fixture.root().join("Aurora.zip");
    write_zip_file(&path, &[("pack.mcmeta", br#"{"pack":{}}"#)]);
    let import = || import_world_datapacks_in_root(&fixture.state, &fixture.game, "Aurora",
        vec![path.to_string_lossy().into_owned()]);
    import().unwrap();
    assert!(import().is_err());
    let mut statuses: Vec<_> = fixture.state.control.list().into_iter()
        .filter(|job| job.kind == "local-resource-import").map(|job| job.status).collect();
    statuses.sort();
    assert_eq!(statuses, ["completed", "failed"]);

    fs::remove_file(world.join("datapacks/Aurora.zip")).unwrap();
    let state = Arc::new(fixture.state);
    let weak = Arc::downgrade(&state);
    state.control.set_emitter(move |_| {
        let state = weak.upgrade().unwrap();
        if let Some(task) = state.control.list().iter().find(|job| job.status == "running") {
            state.control.cancel(&task.id);
        }
    });
    let cancelled = import_world_datapacks_in_root(&state, &fixture.game, "Aurora",
        vec![path.to_string_lossy().into_owned()]);
    assert_eq!(cancelled.unwrap_err().code, "download.cancelled");
    assert!(state.control.list().iter().any(|job| job.status == "cancelled"));
    assert!(!world.join("datapacks/Aurora.zip").exists());
}

#[test]
fn rejected_datapack_entry_leaves_no_part_of_the_batch() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/World");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"nbt").unwrap();
    let paths = ["first.zip", ".datapack-import-reserved.zip"].map(|name| {
        let source = fixture.root().join(name);
        write_zip_file(&source, &[("pack.mcmeta", br#"{"pack":{}}"#)]);
        source.to_string_lossy().into_owned()
    });
    let result = import_world_datapacks_in_root(&fixture.state, &fixture.game, "World", paths.into());
    assert_eq!(result.unwrap_err().code, DATAPACK_INVALID);
    assert_eq!(crate::parts::file_count(world.join("datapacks")), 0);
}

#[test]
fn datapack_import_requires_bounded_pack_objects_but_listing_is_tolerant() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _entered = runtime.enter();
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/World");
    let packs = world.join("datapacks");
    fs::create_dir_all(&packs).unwrap();
    fs::write(world.join("level.dat"), b"nbt").unwrap();
    let mut oversized = br#"{"pack":{}}"#.to_vec();
    oversized.resize(MAX_PACK_MCMETA_BYTES as usize + 1, b' ');
    for (i, meta) in [b"{".as_slice(), br#"{}"#, br#"{"pack":[]}"#, &oversized].into_iter().enumerate() {
        let name = format!("pack{i}.zip");
        let source = fixture.root().join(&name);
        write_zip_file(&source, &[("pack.mcmeta", meta)]);
        let result = import_world_datapacks_in_root(
            &fixture.state, &fixture.game, "World", vec![source.to_string_lossy().into_owned()],
        );
        assert_eq!(result.unwrap_err().code, DATAPACK_INVALID);
        assert!(!packs.join(&name).exists());
        fs::copy(&source, packs.join(name)).unwrap();
    }
    let listed = list_world_datapacks_in_root(&fixture.game, "World").unwrap();
    assert_eq!(listed.len(), 4);
    assert!(listed.iter().all(|pack| pack.description.is_none() && pack.pack_format.is_none()));
}

#[test]
fn u2_datapacks_list_import_toggle_and_delete_roundtrip() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::task::spawn_blocking(move || {
                let fixture = crate::state::SameRootFixture::new();
                let world = fixture.game.join("saves/Survival");
                fs::create_dir_all(world.join("datapacks")).unwrap();
                fs::write(world.join("level.dat"), b"level").unwrap();

                // Directory datapack with JSON text component description and min_format
                let folder_pack = world.join("datapacks/VanillaTweaks");
                fs::create_dir_all(folder_pack.join("data")).unwrap();
                fs::write(
                    folder_pack.join("pack.mcmeta"),
                    r#"{"pack":{"min_format":[88,0],"description":{"text":"§aNice ","extra":[{"text":"Tweaks"}]}}}"#.as_bytes(),
                )
                .unwrap();
                fs::write(folder_pack.join("data/fn.mcfunction"), b"say hi").unwrap();

                // Unrelated folder and file must be ignored and non-deletable
                fs::create_dir_all(world.join("datapacks/NotAPack")).unwrap();
                fs::write(world.join("datapacks/readme.txt"), b"note").unwrap();

                // Import valid zip datapack and reject zip without pack.mcmeta
                let external = fixture.root().join("imports");
                fs::create_dir_all(&external).unwrap();
                let valid_zip = external.join("Terralith.zip");
                write_zip_file(
                    &valid_zip,
                    &[(
                        "pack.mcmeta",
                        br#"{"pack":{"pack_format":48,"description":"Overworld terrain"}}"#,
                    )],
                );
                let invalid_zip = external.join("NotADatapack.zip");
                write_zip_file(&invalid_zip, &[("hello.txt", b"no mcmeta")]);

                let bad = import_world_datapacks_in_root(
                    &fixture.state,
                    &fixture.game,
                    "Survival",
                    vec![invalid_zip.to_string_lossy().into_owned()],
                );
                assert_eq!(bad.unwrap_err().code, DATAPACK_INVALID);
                assert!(!world.join("datapacks/NotADatapack.zip").exists());

                let imported = import_world_datapacks_in_root(
                    &fixture.state,
                    &fixture.game,
                    "Survival",
                    vec![valid_zip.to_string_lossy().into_owned()],
                )
                .unwrap();
                assert_eq!(imported.len(), 1);
                assert_eq!(imported[0].file_name, "Terralith.zip");
                assert_eq!(imported[0].name, "Terralith");
                assert!(imported[0].enabled);
                assert!(!imported[0].is_directory);
                assert_eq!(imported[0].pack_format, Some(48));
                assert_eq!(imported[0].description.as_deref(), Some("Overworld terrain"));

                // A `.ZIP` picked by the case-insensitive file dialog is
                // published as `.zip`; Minecraft only discovers that suffix.
                let upper_zip = external.join("Uppercase.ZIP");
                write_zip_file(
                    &upper_zip,
                    &[("pack.mcmeta", br#"{"pack":{"pack_format":48,"description":"Case"}}"#)],
                );
                let upper = import_world_datapacks_in_root(
                    &fixture.state,
                    &fixture.game,
                    "Survival",
                    vec![upper_zip.to_string_lossy().into_owned()],
                )
                .unwrap();
                assert_eq!(upper[0].file_name, "Uppercase.zip");
                assert!(upper[0].enabled);
                assert!(world.join("datapacks/Uppercase.zip").is_file());
                // Case-insensitive filesystems resolve both spellings, so
                // compare the exact directory entry names.
                let names = fs::read_dir(world.join("datapacks"))
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                assert!(names.iter().any(|name| name == "Uppercase.zip"));
                assert!(!names.iter().any(|name| name == "Uppercase.ZIP"));

                // Duplicate import refuses without overwriting
                let dup = import_world_datapacks_in_root(
                    &fixture.state,
                    &fixture.game,
                    "Survival",
                    vec![valid_zip.to_string_lossy().into_owned()],
                );
                assert_eq!(dup.unwrap_err().code, DATAPACK_EXISTS);

                let listed = list_world_datapacks_in_root(&fixture.game, "Survival").unwrap();
                assert_eq!(listed.len(), 3);
                assert_eq!(listed[0].name, "Terralith");
                assert_eq!(listed[1].name, "Uppercase");
                assert_eq!(listed[2].name, "VanillaTweaks");
                assert!(listed[2].is_directory);
                assert_eq!(listed[2].pack_format, Some(88));
                assert_eq!(listed[2].description.as_deref(), Some("Nice Tweaks"));

                // Toggle zip off and back on, and toggle directory off
                let disabled_zip = toggle_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip").unwrap();
                assert!(!disabled_zip.enabled);
                assert_eq!(disabled_zip.file_name, "Terralith.zip.disabled");
                let reenabled = toggle_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip.disabled").unwrap();
                assert!(reenabled.enabled);
                assert_eq!(reenabled.file_name, "Terralith.zip");

                let disabled_dir = toggle_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks").unwrap();
                assert!(!disabled_dir.enabled);
                assert_eq!(disabled_dir.file_name, "VanillaTweaks.disabled");
                // Minecraft discovers any directory with a top-level
                // pack.mcmeta, regardless of the folder name.
                assert!(
                    !world.join("datapacks/VanillaTweaks.disabled/pack.mcmeta").exists(),
                    "a disabled directory pack must not keep a discoverable manifest"
                );
                assert!(world.join("datapacks/VanillaTweaks.disabled/pack.mcmeta.disabled").is_file());
                let disabled_listed = list_world_datapacks_in_root(&fixture.game, "Survival").unwrap();
                let disabled_entry = disabled_listed.iter().find(|pack| pack.name == "VanillaTweaks").unwrap();
                assert!(!disabled_entry.enabled);
                assert_eq!(disabled_entry.description.as_deref(), Some("Nice Tweaks"));

                // Re-enable the directory pack and check the manifest came back.
                let enabled_dir = toggle_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks.disabled").unwrap();
                assert!(enabled_dir.enabled);
                assert_eq!(enabled_dir.file_name, "VanillaTweaks");
                assert!(world.join("datapacks/VanillaTweaks/pack.mcmeta").is_file());
                assert!(!world.join("datapacks/VanillaTweaks/pack.mcmeta.disabled").exists());

                // Refuses deleting non-datapack files/folders
                assert_eq!(
                    delete_world_datapack_in_root(&fixture.game, "Survival", "readme.txt").unwrap_err(),
                    DATAPACK_NOT_FOUND
                );
                assert_eq!(
                    delete_world_datapack_in_root(&fixture.game, "Survival", "NotAPack").unwrap_err(),
                    DATAPACK_NOT_FOUND
                );
                assert!(world.join("datapacks/readme.txt").is_file());
                assert!(world.join("datapacks/NotAPack").is_dir());

                // Delete all valid datapacks
                delete_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip").unwrap();
                delete_world_datapack_in_root(&fixture.game, "Survival", "Uppercase.zip").unwrap();
                delete_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks").unwrap();
                assert!(list_world_datapacks_in_root(&fixture.game, "Survival").unwrap().is_empty());
            })
            .await
            .unwrap();
        });
}

/// Every folder and file under `dir`, with each file's bytes.
fn tree_snapshot(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
    let mut snapshot = std::collections::BTreeMap::new();
    let mut queue = vec![dir.to_path_buf()];
    while let Some(current) = queue.pop() {
        for entry in fs::read_dir(&current).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Kaspersky's System Watcher backs a changed file up as
            // `<NAME IN CAPITALS>.tmp` and deletes it again; the launcher
            // never writes such a name, so it is not part of the tree.
            if crate::parts::scanner_copy(&name) {
                continue;
            }
            let path = entry.path();
            let relative = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    snapshot.insert(format!("{relative}/"), None);
                    queue.push(path);
                }
                Ok(meta) if meta.is_file() => match fs::read(&path) {
                    Ok(bytes) => { snapshot.insert(relative, Some(bytes)); }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => panic!("{relative}: {error}"),
                },
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => panic!("{relative}: {error}"),
            }
        }
    }
    snapshot
}

fn datapack_dir(world: &Path, folder: &str, manifests: &[&str]) -> PathBuf {
    let dir = world.join("datapacks").join(folder);
    fs::create_dir_all(dir.join("data")).unwrap();
    fs::write(dir.join("data/fn.mcfunction"), b"say hi").unwrap();
    for manifest in manifests {
        let description = format!("{folder} {manifest}");
        fs::write(dir.join(manifest), format!(r#"{{"pack":{{"pack_format":15,"description":"{description}"}}}}"#)).unwrap();
    }
    dir
}

/// Folders in every state the launcher, an older launcher, an interrupted
/// toggle or a hand edit can leave.
fn datapack_states(world: &Path) {
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();
    datapack_dir(world, "Active", &["pack.mcmeta"]);
    // An older launcher renamed only the folder: the game still loads it.
    datapack_dir(world, "LegacyPack.disabled", &["pack.mcmeta"]);
    datapack_dir(world, "Proper.disabled", &["pack.mcmeta.disabled"]);
    // Renamed back by hand, or interrupted between the two renames.
    datapack_dir(world, "HalfOn", &["pack.mcmeta.disabled"]);
    datapack_dir(world, "Both.disabled", &["pack.mcmeta", "pack.mcmeta.disabled"]);
    datapack_dir(world, "Both", &["pack.mcmeta", "pack.mcmeta.disabled"]);
    fs::create_dir_all(world.join("datapacks/NotAPack")).unwrap();
    fs::write(world.join("datapacks/readme.txt"), b"note").unwrap();
    write_zip_file(
        &world.join("datapacks/Shouty.ZIP"),
        &[("pack.mcmeta", br#"{"pack":{"pack_format":15,"description":"Shout"}}"#)],
    );
    write_zip_file(
        &world.join("datapacks/Off.zip.disabled"),
        &[("pack.mcmeta", br#"{"pack":{"pack_format":15,"description":"Off"}}"#)],
    );
}

#[cfg(windows)]
#[test]
fn aurora_datapack_toggle_keeps_files_that_arrive_during_retry() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Aurora");
    datapack_states(&world);
    for (name, file) in [
        ("Off.zip.disabled", "Off.zip"),
        ("HalfOn", "HalfOn/pack.mcmeta"),
    ] {
        let target = world.join("datapacks").join(file);
        let source = world.join("datapacks").join(format!("{file}.disabled"));
        let original = fs::read(&source).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&source).unwrap();
        let appeared = target.clone();
        crate::storage::ON_SHARING_VIOLATION.set(Some(Box::new(move || {
            fs::write(appeared, b"external").unwrap();
        })));
        let result = crate::storage::with_transient_lock(lock, || {
            toggle_world_datapack_in_root(&fixture.game, "Aurora", name)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(source).unwrap(), original);
        assert_eq!(fs::read(target).unwrap(), b"external");
    }
}

#[cfg(windows)]
#[test]
fn datapack_delete_held_folder_or_zip_keeps_every_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Held");
    datapack_states(&world);
    let before = tree_snapshot(&world);
    for (name, held) in [("Off.zip.disabled", "Off.zip.disabled"), ("Active", "Active/data/fn.mcfunction")] {
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(world.join("datapacks").join(held)).unwrap();
        assert!(delete_world_datapack_in_root(&fixture.game, "Held", name).is_err());
        drop(lock);
        assert!(tree_snapshot(&world) == before, "failed delete damaged {name}");
    }
}

#[cfg(windows)]
#[test]
fn datapack_partial_delete_stays_out_of_world_and_backups_until_rescan() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Partial");
    datapack_states(&world);
    let pack = world.join("datapacks/Active");
    let held = std::sync::Arc::new(std::sync::Mutex::new(None));
    let hold = |relative: &'static str| {
        let handle = held.clone();
        let scratch = fixture.game.join(".launcher-temp");
        crate::test_points::hook(&pack, "datapack-moved", move || {
            use std::os::windows::fs::OpenOptionsExt;
            let moved = fs::read_dir(&scratch).unwrap().flatten()
                .map(|entry| entry.path().join(format!(".datapack-{}", crate::storage::sha256_bytes(b"Partial"))))
                .find(|path| path.is_dir()).unwrap();
            let path = moved.join(relative);
            let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
            *handle.lock().unwrap() = Some((path, lock));
        });
    };
    let before = tree_snapshot(&world);
    hold("pack.mcmeta");
    let release = held.clone();
    crate::test_points::hook(&pack, "datapack-rollback", move || { release.lock().unwrap().take(); });
    assert!(delete_world_datapack_in_root(&fixture.game, "Partial", "Active").is_err());
    assert!(tree_snapshot(&world) == before, "the complete pack must be restored");

    hold("data/fn.mcfunction");
    let result = delete_world_datapack_in_root(&fixture.game, "Partial", "Active");
    let (location, lock) = held.lock().unwrap().take().unwrap();
    drop(lock);
    assert!(result.is_ok(), "partial deletion returned {result:?}");
    assert!(!pack.exists());
    assert!(location.is_file() && !location.starts_with(&world));
    let files = crate::file_inventory::collect_instance_files_controlled(&fixture.game, None).unwrap();
    assert!(!files.iter().any(|file| file.relative.contains(".datapack-")));
    sweep_removed_packs(&fixture.game, "Partial");
    let listed = list_world_datapacks_in_root(&fixture.game, "Partial").unwrap();
    assert!(!listed.iter().any(|item| item.file_name == "Active"));
    assert!(!location.exists());
}

/// The list opens while something installs, and leaves a deletion under way alone.
#[test]
fn listing_datapacks_never_waits_for_another_operation() {
    let fixture = crate::state::SameRootFixture::new();
    datapack_states(&fixture.game.join("saves/Busy"));
    let left = fixture.game.join(format!(
        ".launcher-temp/.stale-{}/.datapack-{}", uuid::Uuid::new_v4(), crate::storage::sha256_bytes(b"Busy"),
    ));
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("pack.mcmeta"), "left").unwrap();
    let state = std::sync::Arc::new(fixture.state);
    let list = || tokio::time::timeout(std::time::Duration::from_secs(10), crate::datapacks::list_world_datapacks_for_state(
        &state, fixture.instance.version_id.clone(), Some(fixture.instance.id.clone()), "Busy".into(),
    ));
    tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
        let busy = state.operation.lock().await;
        assert!(!list().await.expect("the list waited").unwrap().is_empty());
        assert!(left.exists());
        drop(busy);
        list().await.unwrap().unwrap();
        assert!(!left.exists());
    });
}

#[test]
fn datapack_cleanup_only_removes_exact_names_for_this_world() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Exact");
    datapack_states(&world);
    let scratch = fixture.game.join(".launcher-temp");
    let create = |token: String, world: &str| {
        let dir = scratch.join(format!(".stale-{token}/.datapack-{}", crate::storage::sha256_bytes(world.as_bytes())));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("pack.mcmeta"), "keep").unwrap();
        dir
    };
    let other = create(uuid::Uuid::new_v4().to_string(), "Other");
    let similar = create(format!("{}-copy", uuid::Uuid::new_v4()), "Exact");
    let ours = create(uuid::Uuid::new_v4().to_string(), "Exact");
    delete_world_datapack_in_root(&fixture.game, "Exact", "Active").unwrap();
    assert!(!ours.exists(), "delete left stale pack");
    let retry = create(uuid::Uuid::new_v4().to_string(), "Exact");
    let missing = fixture.game.join("missing.zip").to_string_lossy().into_owned();
    assert!(import_world_datapacks_in_root(&fixture.state, &fixture.game, "Exact", vec![missing]).is_err());
    assert!(!retry.exists(), "import left stale pack");
    assert!(other.join("pack.mcmeta").is_file() && similar.join("pack.mcmeta").is_file());
}

#[test]
fn u2_listing_datapacks_changes_nothing_and_reports_what_the_game_loads() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/States");
    datapack_states(&world);
    let before = tree_snapshot(&world);

    let listed = list_world_datapacks_in_root(&fixture.game, "States").unwrap();
    list_world_datapacks_in_root(&fixture.game, "States").unwrap();
    assert_eq!(tree_snapshot(&world), before, "listing leaves every file and folder byte-for-byte as it was");

    let state = |file_name: &str| {
        let pack = listed.iter().find(|pack| pack.file_name == file_name).unwrap_or_else(|| panic!("{file_name}"));
        (pack.name.as_str(), pack.enabled, pack.description.as_deref().unwrap_or(""))
    };
    assert_eq!(state("Active"), ("Active", true, "Active pack.mcmeta"));
    // The game loads a folder with pack.mcmeta whatever its name.
    assert_eq!(state("LegacyPack.disabled"), ("LegacyPack", true, "LegacyPack.disabled pack.mcmeta"));
    assert_eq!(state("Proper.disabled"), ("Proper", false, "Proper.disabled pack.mcmeta.disabled"));
    assert_eq!(state("HalfOn"), ("HalfOn", false, "HalfOn pack.mcmeta.disabled"));
    assert_eq!(state("Both.disabled"), ("Both", true, "Both.disabled pack.mcmeta"));
    assert_eq!(state("Both"), ("Both", true, "Both pack.mcmeta"));
    // Minecraft only loads a lowercase `.zip` suffix.
    assert_eq!(state("Shouty.ZIP"), ("Shouty", false, "Shout"));
    assert_eq!(state("Off.zip.disabled"), ("Off", false, "Off"));
    assert_eq!(listed.len(), 8, "a folder or file that is no data pack is not listed");
}

#[test]
fn u2_datapack_toggle_repairs_every_half_state_and_refuses_two_manifests() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/States");
    datapack_states(&world);
    let packs = world.join("datapacks");
    let toggle = |file_name: &str| toggle_world_datapack_in_root(&fixture.game, "States", file_name);

    // A legacy folder the game still loads disables in place.
    let legacy = toggle("LegacyPack.disabled").unwrap();
    assert_eq!((legacy.file_name.as_str(), legacy.enabled), ("LegacyPack.disabled", false));
    assert!(!packs.join("LegacyPack.disabled/pack.mcmeta").exists());
    assert_eq!(
        fs::read(packs.join("LegacyPack.disabled/pack.mcmeta.disabled")).unwrap(),
        br#"{"pack":{"pack_format":15,"description":"LegacyPack.disabled pack.mcmeta"}}"#
    );
    let legacy = toggle("LegacyPack.disabled").unwrap();
    assert_eq!((legacy.file_name.as_str(), legacy.enabled), ("LegacyPack", true));
    assert!(packs.join("LegacyPack/pack.mcmeta").is_file());
    assert!(!packs.join("LegacyPack/pack.mcmeta.disabled").exists());

    // A folder without the suffix that holds only the disabled manifest
    // enables in place, and disables normally afterwards.
    let half = toggle("HalfOn").unwrap();
    assert_eq!((half.file_name.as_str(), half.enabled), ("HalfOn", true));
    assert!(packs.join("HalfOn/pack.mcmeta").is_file());
    assert!(!packs.join("HalfOn/pack.mcmeta.disabled").exists());
    let half = toggle("HalfOn").unwrap();
    assert_eq!((half.file_name.as_str(), half.enabled), ("HalfOn.disabled", false));
    assert!(packs.join("HalfOn.disabled/pack.mcmeta.disabled").is_file());

    // Two manifests: neither is overwritten, and the refusal says why.
    for both in ["Both.disabled", "Both"] {
        let before = tree_snapshot(&packs.join(both));
        assert_eq!(toggle(both).unwrap_err(), DATAPACK_MANIFEST_CONFLICT);
        assert_eq!(tree_snapshot(&packs.join(both)), before, "{both}");
    }

    // A `.ZIP` from an earlier import enables under the suffix the game loads.
    let fixed = toggle("Shouty.ZIP").unwrap();
    assert_eq!((fixed.file_name.as_str(), fixed.enabled), ("Shouty.zip", true));
    let names = fs::read_dir(&packs)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(names.iter().any(|name| name == "Shouty.zip"));
    assert!(!names.iter().any(|name| name == "Shouty.ZIP"));
}

#[cfg(windows)]
#[test]
fn u2_datapack_toggle_undoes_the_manifest_rename_when_the_folder_cannot_move() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Held");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();
    let packs = world.join("datapacks");
    // A file the game (or an editor) holds open keeps its folder from moving.
    let hold = |dir: &Path| {
        fs::OpenOptions::new().read(true).share_mode(0x1).open(dir.join("data/fn.mcfunction")).unwrap()
    };

    let on = datapack_dir(&world, "OnPack", &["pack.mcmeta"]);
    let held = hold(&on);
    assert_eq!(toggle_world_datapack_in_root(&fixture.game, "Held", "OnPack").unwrap_err(), toggle_failure());
    assert!(on.join("pack.mcmeta").is_file(), "the manifest rename was undone");
    assert!(!on.join("pack.mcmeta.disabled").exists());
    assert!(!packs.join("OnPack.disabled").exists());
    drop(held);
    assert!(!toggle_world_datapack_in_root(&fixture.game, "Held", "OnPack").unwrap().enabled);

    let off = datapack_dir(&world, "OffPack.disabled", &["pack.mcmeta.disabled"]);
    let held = hold(&off);
    assert_eq!(toggle_world_datapack_in_root(&fixture.game, "Held", "OffPack.disabled").unwrap_err(), toggle_failure());
    assert!(off.join("pack.mcmeta.disabled").is_file(), "the manifest rename was undone");
    assert!(!off.join("pack.mcmeta").exists());
    assert!(!packs.join("OffPack").exists());
    drop(held);
    assert!(toggle_world_datapack_in_root(&fixture.game, "Held", "OffPack.disabled").unwrap().enabled);
}

#[test]
fn u2_a_scanner_copy_does_not_change_a_datapack_scan_or_toggle() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/Scan");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();
    let dir = datapack_dir(&world, "ScanPack", &["pack.mcmeta"]);
    let before = dir_size_bounded(&dir).unwrap();
    // Kaspersky backs changed files up as an upper-case `.tmp` copy next to
    // them. It is not part of the pack, whether it is present or removed
    // while the folder is listed.
    fs::write(dir.join("data/FN.MCFUNCTION.tmp"), vec![0u8; 4096]).unwrap();
    assert_eq!(dir_size_bounded(&dir).unwrap(), before);
    let pack = read_datapack_entry(&dir, "ScanPack").unwrap().unwrap();
    assert!(pack.enabled);
    let toggled = toggle_world_datapack_in_root(&fixture.game, "Scan", "ScanPack").unwrap();
    assert!(!toggled.enabled);
    assert!(world.join("datapacks/ScanPack.disabled").is_dir());
}

#[cfg(windows)]
#[test]
fn a_transient_sharing_violation_is_retried_and_a_persistent_one_surfaces() {
    let mut attempts = 0;
    let value = retry_transient_io(|| {
        attempts += 1;
        if attempts < 3 {
            Err(std::io::Error::from_raw_os_error(32))
        } else {
            Ok(42)
        }
    })
    .unwrap();
    assert_eq!((value, attempts), (42, 3));
    let error = retry_transient_io(|| Err::<(), _>(std::io::Error::from_raw_os_error(32))).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(32));
}

#[test]
fn u2_datapacks_refuse_running_game_and_linked_directories() {
    let fixture = crate::state::SameRootFixture::new();
    let world = fixture.game.join("saves/WorldA");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), b"level").unwrap();

    let (root, _) = game_root(&fixture.state, &fixture.instance.version_id, Some(&fixture.instance.id)).unwrap();
    fixture.mark_running();
    let err = stopped_game_root(&fixture.state, &root, Some(&fixture.instance.id)).unwrap_err();
    assert_eq!(crate::errors::expected(err).code, "instance.running");

    #[cfg(windows)]
    {
        let outside = fixture.root().join("outside-datapacks");
        fs::create_dir_all(&outside).unwrap();
        let linked_dir = world.join("datapacks");
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(linked_dir.to_string_lossy().replace('/', r"\"))
            .arg(outside.to_string_lossy().replace('/', r"\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let res = list_world_datapacks_in_root(&fixture.game, "WorldA");
        assert!(res.is_err(), "linked datapacks directory must be refused");
        let stage = fixture.game.join(format!(".launcher-temp/.stale-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&stage).unwrap();
        let link = stage.join(format!(".datapack-{}", crate::storage::sha256_bytes(b"WorldA")));
        fs::rename(&linked_dir, &link).unwrap();
        fs::write(outside.join("keep"), b"untouched").unwrap();
        sweep_removed_packs(&fixture.game, "WorldA");
        assert!(link.exists() && outside.join("keep").exists());
        fs::remove_dir(&link).unwrap();
    }
}
