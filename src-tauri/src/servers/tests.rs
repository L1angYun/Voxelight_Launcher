
use super::*;


#[test]
fn status_deadline_includes_lookup_and_slow_partial_reads() {
    tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
        let (mut reader, mut writer) = tokio::io::duplex(16);
        let response = async {
            use tokio::io::AsyncWriteExt;
            tokio::time::sleep(Duration::from_millis(15)).await;
            let send = async {
                for byte in varint(u32::MAX) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    writer.write_all(&[byte]).await.unwrap();
                }
            };
            let (_, read) = futures_util::future::join(send, read_varint(&mut reader)).await;
            read?;
            Err(AppError::internal("late response"))
        };
        let status = status_before(
            "example.invalid".into(), Instant::now() + Duration::from_millis(30), response,
        ).await;
        assert!(!status.online);
        assert_eq!(status.error.as_deref(), Some("服务器状态查询超时"));
    });
}

#[test]
fn addresses_handle_ipv6_and_reject_urls() {
    assert_eq!(split_address("[::1]:25566").unwrap(), ("::1".into(), 25566));
    assert_eq!(
        split_address("example.org").unwrap(),
        ("example.org".into(), 25565)
    );
    assert!(split_address("https://example.org").is_err());
    assert!(split_address("host:0").is_err());
}
#[test]
fn nbt_server_entries_preserve_unknown_fields() {
    let mut row = HashMap::new();
    row.insert("name".into(), Nbt::String("Test".into()));
    row.insert("ip".into(), Nbt::String("localhost:25565".into()));
    row.insert("acceptTextures".into(), Nbt::Byte(1));
    let root = HashMap::from([("servers".into(), Nbt::List(vec![Nbt::Compound(row)]))]);
    let bytes = fastnbt::to_bytes(&root).unwrap();
    let decoded = fastnbt::from_bytes(&bytes).unwrap();
    assert_eq!(entries(&decoded, &[0; 32])[0].address, "localhost:25565");
    assert_eq!(root, decoded);
}

#[test]
fn servers_limit_compound_and_list_depth_before_deserializing() {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"), version_id: "A", instance_id: None,
    };
    for depth in [64, 65, 4096] {
        let mut compounds = [10, 0, 0].repeat(depth);
        compounds.extend(vec![0; depth]);
        let mut lists = vec![10, 0, 0, 9, 0, 0];
        lists.extend([9, 0, 0, 0, 1].repeat(depth - 2));
        lists.extend([0; 6]);
        for data in [compounds, lists] {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&data).unwrap();
            for bytes in [data, encoder.finish().unwrap()] {
                fs::write(&target.path, bytes).unwrap();
                let result = read_servers(&target);
                if depth == 64 {
                    result.unwrap();
                } else {
                    assert!(result.err().unwrap().starts_with("servers.dat 格式错误"));
                }
            }
        }
    }
}

fn fixture_bytes(marker: i8) -> Vec<u8> {
    let row = Nbt::Compound(HashMap::from([
        ("name".into(), Nbt::String("Fixture bookmark".into())),
        ("ip".into(), Nbt::String("bookmark.example.invalid".into())),
        ("acceptTextures".into(), Nbt::Byte(marker)),
    ]));
    fastnbt::to_bytes(&HashMap::from([(
        "servers".to_string(),
        Nbt::List(vec![row.clone(), row]),
    )]))
    .unwrap()
}

fn fixture_with_size(size: usize) -> Vec<u8> {
    let mut root: HashMap<String, Nbt> = fastnbt::from_bytes(&fixture_bytes(1)).unwrap();
    root.insert(
        "padding".into(),
        Nbt::ByteArray(fastnbt::ByteArray::new(vec![])),
    );
    let overhead = fastnbt::to_bytes(&root).unwrap().len();
    root.insert(
        "padding".into(),
        Nbt::ByteArray(fastnbt::ByteArray::new(vec![0; size - overhead])),
    );
    let bytes = fastnbt::to_bytes(&root).unwrap();
    assert_eq!(bytes.len(), size);
    bytes
}

#[test]
fn saving_servers_checks_raw_and_gzip_sizes_before_backup() {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"), version_id: "A", instance_id: None,
    };
    let full = fixture_with_size(MAX_SERVERS_FILE_BYTES as usize);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&full).unwrap();
    for (original, error) in [(full, "服务器列表文件过大"), (encoder.finish().unwrap(), "服务器列表解压过大")] {
        fs::write(&target.path, &original).unwrap();
        let entry = ServerInput {
            name: "New bookmark".into(), address: "new.example.invalid".into(), hide_address: false,
        };
        assert_eq!(save_server_inner(&target, entry, None, None).unwrap_err().detail.as_deref(), Some(error));
        assert!(fs::read(&target.path).unwrap() == original);
        assert_eq!(crate::parts::file_count(directory.path()), 1);
    }

    // Incompressible data at the raw limit exceeds the stored limit after gzip framing.
    let mut file = read_servers(&target).unwrap();
    let Some(Nbt::ByteArray(padding)) = file.root.get_mut("padding") else { panic!() };
    let mut seed = 1u32;
    for byte in padding.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *byte = seed as i8;
    }
    let before = fs::read(&target.path).unwrap();
    assert_eq!(write_servers(&target, &file).unwrap_err().detail.as_deref(), Some("服务器列表文件过大"));
    assert!(fs::read(&target.path).unwrap() == before);
    assert_eq!(crate::parts::file_count(directory.path()), 1);
}

fn assert_servers_file_limit(gzip: bool, expected_error: &str) {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"),
        version_id: "A",
        instance_id: None,
    };
    let encode = |size| {
        let bytes = fixture_with_size(size);
        if gzip {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&bytes).unwrap();
            encoder.finish().unwrap()
        } else {
            bytes
        }
    };
    let limit = 16 * 1024 * 1024;
    fs::write(&target.path, encode(limit)).unwrap();
    let accepted = read_servers(&target).unwrap();
    assert_eq!(accepted.gzip, gzip);
    assert_eq!(entries(&accepted.root, &accepted.snapshot).len(), 2);
    drop(accepted);

    let original = encode(limit + 1);
    if gzip {
        assert!(original.len() < limit, "must reach the decoded size check");
    } else {
        assert_eq!(original.len(), limit + 1);
    }
    fs::write(&target.path, &original).unwrap();
    assert_eq!(read_servers(&target).err().as_deref(), Some(expected_error));
    let error = save_server_inner(
        &target,
        ServerInput {
            name: "New bookmark".into(),
            address: "new.example.invalid".into(),
            hide_address: false,
        },
        None,
        None,
    )
    .unwrap_err();
    assert_eq!(error.detail.as_deref(), Some(expected_error));
    assert!(
        fs::read(&target.path).unwrap() == original,
        "original bytes were changed"
    );
    assert_eq!(crate::parts::file_count(directory.path()), 1);
}

#[test]
fn m08_servers_raw_file_rejects_bytes_beyond_sixteen_mib() {
    assert_servers_file_limit(false, "服务器列表文件过大");
}

#[cfg(windows)]
#[test]
fn m08_servers_rejects_oversized_file_without_reading_its_data() {
    // Read-transfer counters are per process. The isolated child runs
    // only this test, so other tests cannot inflate the measured reads.
    const CHILD: &str = "VOXELIGHT_M08_COUNTED_READ_CHILD";
    const TEST: &str = "servers::tests::m08_servers_rejects_oversized_file_without_reading_its_data";
    if std::env::var_os(CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD, "1")
            .output().unwrap();
        assert!(child.status.success(), "{}\n{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
        return;
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        reads: u64,
        writes: u64,
        others: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessIoCounters(process: *mut std::ffi::c_void, counters: *mut IoCounters) -> i32;
    }
    let read_bytes = || {
        let mut counters = IoCounters::default();
        // The handle is the current process pseudo-handle; counters has
        // the exact Win32 IO_COUNTERS layout and lives for the call.
        assert_ne!(unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) }, 0);
        counters.read_bytes
    };

    let sandbox = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/server-read-counter").join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&sandbox).unwrap();
    let path = sandbox.join("servers.dat");
    let limit = 16 * 1024 * 1024;
    // Growing EOF avoids writing a full-size fixture.
    fs::File::create(&path).unwrap().set_len(limit + 1).unwrap();
    let before = read_bytes();
    let error = read_servers(&ServerTarget { path: path.clone(), version_id: "A", instance_id: None }).err();
    let transferred = read_bytes() - before;
    let unchanged = fs::metadata(&path).unwrap().len();
    fs::remove_dir_all(&sandbox).unwrap();
    assert_eq!(error.as_deref(), Some("服务器列表文件过大"));
    assert_eq!(unchanged, limit + 1);
    eprintln!("oversized servers.dat read transferred {transferred} bytes");
    assert!(transferred < 64 * 1024, "read {transferred} bytes before rejecting oversized file");
}

#[test]
fn m08_servers_gzip_rejects_decoded_bytes_beyond_sixteen_mib() {
    assert_servers_file_limit(true, "服务器列表解压过大");
}

fn bookmark(target: &ServerTarget<'_>, index: usize) -> ServerExpected {
    let file = read_servers(target).unwrap();
    let row = &entries(&file.root, &file.snapshot)[index];
    ServerExpected {
        index: row.index,
        snapshot: row.snapshot.clone(),
    }
}

#[test]
fn snapshots_reject_cross_environment_and_cross_row_without_writes() {
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests").join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&directory).unwrap();
    let bytes = fixture_bytes(1);
    let a = ServerTarget {
        path: directory.join("servers-a.dat"),
        version_id: "A",
        instance_id: None,
    };
    let b = ServerTarget {
        path: directory.join("servers-b.dat"),
        version_id: "B",
        instance_id: None,
    };
    fs::write(&a.path, &bytes).unwrap();
    fs::write(&b.path, &bytes).unwrap();

    let expected = bookmark(&a, 0);
    assert_eq!(
        remove_server_inner(&b, 0, Some(&expected))
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    let forged_index = ServerExpected {
        index: 1,
        snapshot: expected.snapshot.clone(),
    };
    assert_eq!(
        remove_server_inner(&a, 1, Some(&forged_index))
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    // Shared game directories use the same bytes and path for different version requests.
    let shared_b = ServerTarget {
        path: a.path.clone(),
        version_id: "B",
        instance_id: None,
    };
    assert_eq!(
        remove_server_inner(&shared_b, 0, Some(&expected))
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    assert_eq!(fs::read(&a.path).unwrap(), bytes);
    assert_eq!(fs::read(&b.path).unwrap(), bytes);
    assert_eq!(crate::parts::file_count(&directory), 2);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn changed_file_rejects_stale_edits_and_fresh_edit_and_delete_keep_unknown_nbt() {
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests").join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&directory).unwrap();
    let target = ServerTarget {
        path: directory.join("servers.dat"),
        version_id: "A",
        instance_id: None,
    };
    fs::write(&target.path, fixture_bytes(1)).unwrap();
    let stale = bookmark(&target, 0);
    // A field not represented by ServerEntry changed externally.
    let changed = fixture_bytes(0);
    fs::write(&target.path, &changed).unwrap();
    let input = || ServerInput {
        name: "Edited bookmark".into(),
        address: "edited.example.invalid".into(),
        hide_address: true,
    };

    assert_eq!(
        remove_server_inner(&target, 0, Some(&stale))
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    assert_eq!(
        save_server_inner(&target, input(), Some(0), None)
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    assert_eq!(
        save_server_inner(&target, input(), Some(0), Some(&stale))
            .unwrap_err()
            .code,
        "server.snapshotChanged"
    );
    assert_eq!(crate::parts::file_count(&directory), 1);
    assert_eq!(fs::read(&target.path).unwrap(), changed);

    let edited =
        save_server_inner(&target, input(), Some(0), Some(&bookmark(&target, 0))).unwrap();
    assert_eq!(edited.len(), 2);
    assert_eq!(edited[0].address, "edited.example.invalid");
    assert!(edited[0].hide_address);
    assert_eq!(edited[0].snapshot, bookmark(&target, 0).snapshot);
    let remaining = remove_server_inner(&target, 1, Some(&bookmark(&target, 1))).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].address, "edited.example.invalid");
    let file = read_servers(&target).unwrap();
    let Nbt::List(rows) = &file.root["servers"] else {
        panic!("server rows changed type")
    };
    let Nbt::Compound(row) = &rows[0] else {
        panic!("server row changed type")
    };
    assert_eq!(row["acceptTextures"], Nbt::Byte(0));
    assert_eq!(
        save_server_inner(&target, input(), None, None)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(crate::parts::file_count(&directory), 4);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn audit_b_saving_servers_keeps_only_the_newest_three_launcher_backups() {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"),
        version_id: "A",
        instance_id: None,
    };
    fs::write(&target.path, fixture_bytes(1)).unwrap();
    let now = std::time::SystemTime::now();
    let mut backups = Vec::new();
    for age in [500u64, 400, 300, 200, 100] {
        let before = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        save_server_inner(
            &target,
            ServerInput {
                name: "New bookmark".into(),
                address: "new.example.invalid".into(),
                hide_address: false,
            },
            None,
            None,
        )
        .unwrap();
        let name = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .find(|name| {
                !before.contains(name) && is_launcher_server_backup(name)
            })
            .expect("a save creates a new launcher backup");
        let path = directory.path().join(&name);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(now - Duration::from_secs(age))
            .unwrap();
        backups.push(name);
    }
    let unrelated = [
        directory
            .path()
            .join(format!("servers.dat.backup-{}", uuid::Uuid::new_v4())),
        directory.path().join("servers.dat.backup-not-a-uuid"),
        directory
            .path()
            .join(format!("servers2.dat.backup-{}", uuid::Uuid::new_v4())),
    ];
    for path in &unrelated {
        fs::write(path, b"user file").unwrap();
    }
    let mut kept = fs::read_dir(directory.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| is_launcher_server_backup(name))
        .collect::<Vec<_>>();
    kept.sort();
    assert_eq!(kept.len(), 3, "{kept:?}");
    for expected in &backups[2..] {
        assert!(kept.contains(expected), "{kept:?}");
    }
    for old in &backups[..2] {
        assert!(!kept.contains(old), "{old} should have been removed");
    }
    for path in &unrelated {
        assert!(path.is_file(), "{} must not be removed", path.display());
    }
    drop(directory);
}

#[test]
fn audit_b_pruning_never_deletes_an_unrecorded_uuid_backup() {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"),
        version_id: "A",
        instance_id: None,
    };
    fs::write(&target.path, fixture_bytes(1)).unwrap();
    let hand_made_name = format!("servers.dat.backup-{}", uuid::Uuid::new_v4());
    let hand_made = directory.path().join(&hand_made_name);
    fs::write(&hand_made, b"player copy").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&hand_made)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(5000))
        .unwrap();
    for _ in 0..4 {
        save_server_inner(
            &target,
            ServerInput {
                name: "New bookmark".into(),
                address: "new.example.invalid".into(),
                hide_address: false,
            },
            None,
            None,
        )
        .unwrap();
    }
    assert!(
        hand_made.is_file(),
        "an unrecorded old-pattern backup must never be deleted"
    );
    assert_eq!(fs::read(&hand_made).unwrap(), b"player copy");
    let old_pattern = fs::read_dir(directory.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.strip_prefix("servers.dat.backup-")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id))
        })
        .collect::<Vec<_>>();
    assert_eq!(old_pattern, vec![hand_made_name]);
    drop(directory);
}

#[test]
fn status_reply_distinguishes_malformed_packets_from_no_answer() {
    let error_code = |bytes: &[u8]| tauri::async_runtime::block_on(read_status(bytes)).unwrap_err().code;
    assert_ne!(error_code(&[]), "server.invalidStatus");
    assert_eq!(error_code(&[0x80]), "server.invalidStatus");
    assert_eq!(error_code(&[3, 0]), "server.invalidStatus");
    assert_eq!(error_code(&[1, 1]), "server.invalidStatus");
    assert_eq!(error_code(&[3, 0, 1, b'{']), "server.invalidStatus");
    assert_eq!(error_code(&[4, 0, 2, b'{', b'}']), "server.invalidStatus");
    let status = br#"{"version":{"name":"1.21.1"}}"#;
    let mut packet = vec![status.len() as u8 + 2, 0, status.len() as u8];
    packet.extend_from_slice(status);
    assert_eq!(tauri::async_runtime::block_on(read_status(packet.as_slice())).unwrap()["version"]["name"], "1.21.1");
}

#[test]
fn varint_round_trips_status_handshake_values() {
    for value in [0, 47, 255, 65535, u32::MAX] {
        assert_eq!(
            tauri::async_runtime::block_on(read_varint(&mut std::io::Cursor::new(varint(value)))).unwrap(),
            value
        );
    }
}

#[test]
fn aurora_stale_bookmark_publication_preserves_the_other_edit() {
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"), version_id: "Aurora", instance_id: None,
    };
    let earlier = read_servers(&target).unwrap();
    let other = fixture_bytes(2);
    fs::write(&target.path, &other).unwrap();
    assert_eq!(write_servers(&target, &earlier).unwrap_err().code, "server.snapshotChanged");
    assert_eq!(fs::read(&target.path).unwrap(), other);
    let saved = read_servers(&target).unwrap();
    let path = target.path.clone();
    crate::test_points::hook(directory.path(), "bookmark-publish", move || {
        assert!(lock_bookmarks(path.parent().unwrap()).is_err());
        fs::remove_file(path).unwrap();
    });
    assert_eq!(write_servers(&target, &saved).unwrap_err().code, "server.snapshotChanged");
    assert!(!target.path.exists());
}

#[cfg(windows)]
#[test]
fn aurora_blocked_bookmark_saves_leave_no_copies() {
    use std::os::windows::fs::OpenOptionsExt;
    let directory = crate::staging::StagingDirectory::create(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let target = ServerTarget {
        path: directory.path().join("servers.dat"), version_id: "Aurora", instance_id: None,
    };
    let original = fixture_bytes(1);
    fs::write(&target.path, &original).unwrap();
    let file = read_servers(&target).unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(3).open(&target.path).unwrap();
    for _ in 0..2 {
        assert!(write_servers(&target, &file).is_err());
    }
    drop(lock);
    assert_eq!(fs::read(&target.path).unwrap(), original);
    assert_eq!(crate::parts::file_count(directory.path()), 1);
}
