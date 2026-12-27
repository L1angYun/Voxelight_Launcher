use crate::{
    game_launch::{append_version_launch_arguments, with_launch_preparation},
    models::Config, quick_play::*, state::LauncherState,
    storage::{process_path_text, test_client},
};
use fastnbt::Value as Tag;
use serde_json::json;
use std::io::Write;

const VERSION: &str = "1.21.1";
const PACK: &str = "Aurora";
const FOLDER: &str = "Aurora Valley";

fn profile() -> Value {
    json!({
        "id": VERSION, "mainClass": "net.minecraft.client.main.Main",
        "libraries": [], "arguments": {"game": [
            "--username", "${auth_player_name}",
            "--gameDir", "${game_directory}",
            {
                "rules": [{"action":"allow", "features":{"is_quick_play_singleplayer":true}}],
                "value": ["--quickPlaySingleplayer", "${quickPlaySingleplayer}"]
            }
        ]}
    })
}

struct Fixture {
    state: LauncherState,
    root: PathBuf,
    game: PathBuf,
    _directory: crate::staging::StagingDirectory,
}

impl Fixture {
    fn new() -> Self {
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("quick-play-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let active = directory.path().join("active");
        let root = directory.path().join("other");
        let game = root.join("versions").join(PACK);
        let data = directory.path().join("profile");
        for path in [&active, &game, &data] {
            fs::create_dir_all(path).unwrap();
        }
        let snapshot = Persisted {
            config: Config {
                game_directory: active.to_string_lossy().into_owned(),
                ..Default::default()
            },
            instances: vec![Instance {
                id: "aurora".into(), version_id: PACK.into(), kind: "version".into(),
                game_folder: root.to_string_lossy().into_owned(),
                game_directory: game.to_string_lossy().into_owned(),
                isolated: true, ..Default::default()
            }],
            ..Default::default()
        };
        let mut state = LauncherState::test_fixture(data, snapshot, test_client());
        state.fail_client("离线测试");
        let fixture = Self { state, game, root, _directory: directory };
        fixture.write_profile(VERSION, &profile());
        fixture.write_profile(PACK, &json!({"id": PACK, "inheritsFrom": VERSION}));
        fixture
    }

    fn write_profile(&self, id: &str, metadata: &Value) {
        let dir = self.root.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }

    fn world(&self, folder: &str, time: i64, version: &str) -> PathBuf {
        let world = self.game.join("saves").join(folder);
        fs::create_dir_all(&world).unwrap();
        let mut fields = HashMap::from([
            ("LevelName".into(), Tag::String("Aurora".into())),
            ("GameType".into(), Tag::Int(0)),
            ("hardcore".into(), Tag::Byte(1)),
            ("DataVersion".into(), Tag::Int(3955)),
        ]);
        if time != 0 {
            fields.insert("LastPlayed".into(), Tag::Long(time));
        }
        if !version.is_empty() {
            fields.insert("Version".into(), Tag::Compound(HashMap::from([
                ("Name".into(), Tag::String(version.into())),
                ("Id".into(), Tag::Int(3955)),
            ])));
        }
        let nbt = fastnbt::to_bytes(&HashMap::from([("Data", Tag::Compound(fields))])).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&nbt).unwrap();
        let level = world.join("level.dat");
        fs::write(&level, encoder.finish().unwrap()).unwrap();
        level
    }

    fn worlds(&self) -> Vec<QuickPlayWorld> {
        list(&self.state, PACK, Some("aurora")).unwrap()
    }

    fn target(
        &self, folder: Option<&str>, token: Option<&str>, server: Option<&str>,
    ) -> Result<Option<Target>, String> {
        let snapshot = self.state.snapshot().unwrap();
        resolve(
            &self.state, &snapshot, PACK, Some(&snapshot.instances[0]), &self.game,
            server.map(str::to_owned), folder.map(str::to_owned), token.map(str::to_owned),
        )
    }

    fn args(&self, target: Option<&Target>, metadata: &Value) -> Result<Vec<String>, String> {
        let config = self.state.snapshot()?.config;
        let mut args = Vec::new();
        let variables = HashMap::from([
            ("auth_player_name".into(), "Aurora".into()),
            ("game_directory".into(), process_path_text(&self.game)?),
        ]);
        let count = append_version_launch_arguments(
            &config, None, metadata, &variables, &self.game, "client.jar", None, target, &mut args,
        )?;
        Ok(args.split_off(count))
    }
}

#[test]
fn lists_only_the_five_latest_compatible_worlds_in_the_selected_instance() {
    let f = Fixture::new();
    for i in [3, 7, 1, 6, 2, 5, 4] {
        f.world(&format!("Aurora {i}"), i, VERSION);
    }
    f.world("Missing time", 0, VERSION);
    f.world("Invalid time", -1, VERSION);
    f.world("Overflow", i64::MAX, VERSION);
    f.world("Newer", 12, "1.21.2");
    f.world("Older", 13, "1.21");
    f.world("Unknown", 14, "");
    f.world("Named after loader", 15, PACK);
    f.world(".world-import-Aurora", 16, VERSION);
    fs::write(f.world("Damaged", 17, VERSION), b"invalid").unwrap();
    let path = f.game.join("saves/Aurora 7");
    let before = fs::read(path.join("level.dat")).unwrap();
    let worlds = f.worlds();
    assert_eq!(worlds.iter().map(|w| w.world.last_played.unwrap()).collect::<Vec<_>>(), [7, 6, 5, 4, 3]);
    let first = &worlds[0].world;
    assert_eq!(first.folder_name, "Aurora 7");
    assert_eq!(first.name, "Aurora");
    assert_eq!(first.size_bytes, 0);
    assert_eq!(first.version_name.as_deref(), Some(VERSION));
    assert_eq!(first.data_version, Some(3955));
    assert!(first.hardcore && first.error.is_none() && first.warning.is_none());
    assert_eq!(fs::read(path.join("level.dat")).unwrap(), before);
    assert!(list(&f.state, VERSION, Some("aurora")).is_err());
    assert!(list(&f.state, PACK, None).unwrap().is_empty());
}

#[test]
fn requires_an_effective_singleplayer_declaration_and_a_reliable_base() {
    let f = Fixture::new();
    f.world(FOLDER, 1, VERSION);
    for rule in [
        json!({"action":"allow", "features":{"is_quick_play_multiplayer":true}}),
        json!({"action":"disallow", "features":{"is_quick_play_singleplayer":true}}),
        json!({"action":"allow", "features":{"is_quick_play_singleplayer":false}}),
        json!({"action":"allow", "features":{"is_quick_play_singleplayer":true}, "os":{"name":"linux"}}),
    ] {
        let mut metadata = profile();
        metadata["arguments"]["game"][4]["rules"][0] = rule;
        f.write_profile(VERSION, &metadata);
        assert!(f.worlds().is_empty());
        assert!(f.target(Some(FOLDER), Some(&"0".repeat(64)), None).is_err());
    }
    let mut unknown = profile();
    unknown["id"] = json!(PACK);
    f.write_profile(PACK, &unknown);
    f.world(FOLDER, 1, PACK);
    assert!(f.worlds().is_empty());
    assert!(f.target(Some(FOLDER), Some(&"0".repeat(64)), None).is_err());
}

#[test]
fn passes_the_folder_as_one_literal_argument_and_keeps_other_launches_unchanged() {
    let f = Fixture::new();
    let folder = "Aurora Valley ${auth_player_name}";
    f.world(folder, 1, VERSION);
    let token = f.worlds().remove(0).snapshot;
    let target = f.target(Some(folder), Some(&token), None).unwrap().unwrap();
    let mut metadata = profile();
    metadata["_launcherBaseId"] = json!(VERSION);
    let args = f.args(Some(&target), &metadata).unwrap();
    assert_eq!(&args[args.len() - 2..], ["--quickPlaySingleplayer", folder]);
    assert_eq!(args.iter().filter(|a| *a == "--quickPlaySingleplayer").count(), 1);
    assert!(!f.args(None, &metadata).unwrap().contains(&"--quickPlaySingleplayer".into()));
    metadata["_launcherBaseId"] = json!("1.21.2");
    assert!(f.args(Some(&target), &metadata).is_err());
    let legacy = json!({"mainClass":"net.minecraft.client.main.Main","minecraftArguments":"--username ${auth_player_name}"});
    assert!(f.args(Some(&target), &legacy).is_err());
    assert_eq!(&f.args(None, &legacy).unwrap()[1..3], ["--username", "Aurora"]);
    let server = f.target(None, None, Some("aurora.invalid")).unwrap().unwrap();
    let args = f.args(Some(&server), &legacy).unwrap();
    assert_eq!(&args[args.len() - 4..], ["--server", "aurora.invalid", "--port", "25565"]);
}

#[test]
fn rejects_conflicting_unsafe_missing_or_stale_selections_without_fallback() {
    let f = Fixture::new();
    let level = f.world(FOLDER, 1, VERSION);
    f.world(".world-import-Aurora", 1, VERSION);
    f.world("--server", 1, VERSION);
    f.world("Newer", 2, "1.21.2");
    let token = &f.worlds()[0].snapshot;
    assert!(f.target(Some(FOLDER), Some(token), Some("aurora.invalid")).is_err());
    assert!(f.target(Some(FOLDER), None, None).is_err());
    assert!(f.target(None, Some(token), None).is_err());
    assert!(f.target(Some(FOLDER), Some(""), None).is_err());
    assert!(f.target(Some(FOLDER), Some(&"0".repeat(64)), None).is_err());
    for bad in ["", "..", "../Aurora", "Aurora/Valley", r"Aurora\Valley", "--server",
        ".world-import-Aurora", "Missing", "Newer", "Aurora"] {
        assert_eq!(f.target(Some(bad), Some(token), None).err().as_deref(), Some(UNAVAILABLE), "{bad}");
    }
    assert_eq!(f.worlds().len(), 1);
    let target = f.target(Some(FOLDER), Some(token), None).unwrap().unwrap();
    target.recheck().unwrap();
    let previous = fs::read(&level).unwrap();
    f.world(FOLDER, 2, VERSION);
    let refreshed = f.worlds().remove(0);
    assert_eq!(refreshed.world.last_played, Some(2));
    assert_ne!(&refreshed.snapshot, token);
    assert!(f.target(Some(FOLDER), Some(token), None).is_err());
    assert!(target.recheck().is_err());
    let second = f.target(Some(FOLDER), Some(&refreshed.snapshot), None).unwrap().unwrap();
    fs::write(&level, previous).unwrap();
    assert!(second.recheck().is_err());
    // The first window's snapshot matches again without a new list request.
    assert!(f.target(Some(FOLDER), Some(token), None).is_ok());
    fs::remove_file(level).unwrap();
    assert!(target.recheck().is_err());
    assert!(f.target(Some(FOLDER), Some(token), None).is_err());
}

#[test]
fn a_linked_world_cannot_redirect_a_listing_or_a_launch() {
    let f = Fixture::new();
    f.world(FOLDER, 1, VERSION);
    let token = f.worlds().remove(0).snapshot;
    let target = f.target(Some(FOLDER), Some(&token), None).unwrap().unwrap();
    let link = f.game.join("saves").join(FOLDER);
    let outside = f.root.join("outside");
    fs::rename(&link, &outside).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"]).arg(&link).arg(&outside)
        .output().unwrap().status.success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(f.worlds().is_empty());
    assert!(f.target(Some(FOLDER), Some(&token), None).is_err());
    assert!(target.recheck().is_err());
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}

#[test]
fn conflicting_version_data_and_argument_overrides_are_not_offered() {
    let f = Fixture::new();
    let level = f.world(FOLDER, 1, VERSION);
    let mut nbt: HashMap<String, Tag> = fastnbt::from_bytes(
        &uncompressed_level(&level),
    ).unwrap();
    let original = nbt.clone();
    for (key, value) in [
        ("Id", Tag::Int(3956)), ("Snapshot", Tag::Byte(1)),
        ("Series", Tag::String("other".into())),
    ] {
        nbt.clone_from(&original);
        let Tag::Compound(data) = nbt.get_mut("Data").unwrap() else { unreachable!() };
        let Tag::Compound(version) = data.get_mut("Version").unwrap() else { unreachable!() };
        version.insert(key.into(), value);
        fs::write(&level, fastnbt::to_bytes(&nbt).unwrap()).unwrap();
        assert!(f.worlds().is_empty(), "{key}");
    }
    fs::write(&level, fastnbt::to_bytes(&original).unwrap()).unwrap();
    for extra in [
        json!(["--gameDir", "other"]), json!(["--quickPlayRealms", "123"]),
        json!(["--quickPlaySingleplayer=other"]), json!(["--server", "aurora.invalid"]),
    ] {
        f.write_profile(PACK, &json!({"id": PACK, "inheritsFrom": VERSION, "arguments": {"game": extra}}));
        assert!(f.worlds().is_empty(), "{extra}");
    }
}

fn uncompressed_level(level: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(fs::File::open(level).unwrap()).read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn listing_exposes_a_stable_flat_snapshot_specific_to_the_world() {
    let f = Fixture::new();
    let level = f.world(FOLDER, 1, VERSION);
    let copy = f.game.join("saves/Aurora Copy");
    fs::create_dir_all(&copy).unwrap();
    fs::copy(&level, copy.join("level.dat")).unwrap();
    let rows = serde_json::to_value(f.worlds()).unwrap();
    assert_eq!(rows[0]["folderName"], "Aurora Copy");
    assert_eq!(rows[0]["name"], "Aurora");
    assert_eq!(rows[0]["lastPlayed"], 1);
    assert!(rows[0].get("world").is_none());
    let token = rows[0]["snapshot"].as_str().expect("snapshot");
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(rows[0]["snapshot"], rows[1]["snapshot"]);
    assert_eq!(rows, serde_json::to_value(f.worlds()).unwrap());
}

#[test]
fn snapshots_do_not_cross_instances_versions_or_game_directories() {
    let f = Fixture::new();
    let level = f.world(FOLDER, 1, VERSION);
    let token = f.worlds().remove(0).snapshot;
    let other = f.root.join("other-instance");
    fs::create_dir_all(other.join("saves").join(FOLDER)).unwrap();
    fs::copy(&level, other.join("saves").join(FOLDER).join("level.dat")).unwrap();
    f.write_profile("Aurora 2", &json!({"id":"Aurora 2", "inheritsFrom":VERSION}));
    for (id, version, dir) in [
        ("other", PACK, &f.game), ("aurora", "Aurora 2", &f.game), ("aurora", PACK, &other),
    ] {
        let mut snapshot = f.state.snapshot().unwrap();
        let row = &mut snapshot.instances[0];
        row.id = id.into();
        row.version_id = version.into();
        row.game_directory = dir.to_string_lossy().into_owned();
        let attempt = resolve(
            &f.state, &snapshot, version, Some(&snapshot.instances[0]), dir,
            None, Some(FOLDER.into()), Some(token.clone()),
        );
        assert_eq!(attempt.err().as_deref(), Some(UNAVAILABLE));
    }
}

#[test]
fn cancelled_and_failed_tasks_release_the_instance_for_a_retry() {
    let f = Fixture::new();
    f.world(FOLDER, 1, VERSION);
    let token = &f.worlds()[0].snapshot;
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let state = &f.state;
        for (sent, cancel, expected) in [
            ("", false, Err(UNAVAILABLE.to_string())),
            (token.as_str(), true, Err(crate::downloads::CANCELLED.to_string())),
            (token.as_str(), false, Ok(())),
        ] {
            let task = state.control.reserve_launch(PACK, Some("aurora".into())).unwrap();
            let task_id = task.as_str();
            let dir = &f.game;
            let result = with_launch_preparation(state, task_id, PACK, Some("aurora"), |snapshot| async move {
                let target = resolve(
                    state, &snapshot, PACK, Some(&snapshot.instances[0]), dir,
                    None, Some(FOLDER.into()), Some(sent.into()),
                )?.unwrap();
                state.control.start_game_checked(task_id, |claim| {
                    target.recheck()?;
                    if cancel {
                        state.control.cancel(task_id);
                    }
                    claim()
                }).await
            }).await;
            assert_eq!(result, expected);
            assert!(state.operation.try_lock().is_ok());
        }
        let jobs = state.control.list();
        assert_eq!(jobs.iter().map(|job| job.status.as_str()).collect::<Vec<_>>(),
            ["failed", "cancelled", "completed"]);
    });
}

#[test]
fn a_release_name_alone_cannot_override_the_save_format_version() {
    let f = Fixture::new();
    let level = f.world(FOLDER, 1, VERSION);
    let client = client_jar_path(&f.root, VERSION, false).unwrap();
    let write_client = |version| {
        let mut jar = zip::ZipWriter::new(fs::File::create(&client).unwrap());
        jar.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
        let record = json!({"id": VERSION, "world_version":version, "series_id":"main", "stable":true});
        jar.write_all(record.to_string().as_bytes()).unwrap();
        jar.finish().unwrap();
    };
    let mut metadata = profile();
    metadata["_launcherBaseId"] = json!(VERSION);
    metadata["_launcherClientId"] = json!(VERSION);
    write_client(3955);
    let token = f.worlds().remove(0).snapshot;
    let target = f.target(Some(FOLDER), Some(&token), None).unwrap().unwrap();
    target.verify_client(&metadata, &f.root, PACK).unwrap();
    for version in [3954, 3956] {
        write_client(version);
        assert!(target.verify_client(&metadata, &f.root, PACK).is_err());
        assert!(f.worlds().is_empty());
        assert!(f.target(Some(FOLDER), Some(&token), None).is_err());
    }
    write_client(3955);
    let mut root: HashMap<String, Tag> = fastnbt::from_bytes(&uncompressed_level(&level)).unwrap();
    let Tag::Compound(data) = root.get_mut("Data").unwrap() else { unreachable!() };
    data.remove("DataVersion");
    fs::write(&level, fastnbt::to_bytes(&root).unwrap()).unwrap();
    assert!(f.worlds().is_empty());
}

#[test]
fn aurora_uses_the_private_client_if_the_public_archive_is_broken() {
    let f = Fixture::new();
    f.world(FOLDER, 1, VERSION);
    let public = client_jar_path(&f.root, VERSION, false).unwrap();
    let private = client_jar_path(&f.root, VERSION, true).unwrap();
    fs::write(&public, b"invalid").unwrap();
    assert!(f.worlds().is_empty());
    fs::create_dir_all(private.parent().unwrap()).unwrap();
    let mut jar = zip::ZipWriter::new(fs::File::create(&private).unwrap());
    jar.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
    let info = json!({"id":VERSION, "world_version":3955, "series_id":"main", "stable":true});
    jar.write_all(info.to_string().as_bytes()).unwrap();
    drop(jar.finish().unwrap());
    let token = f.worlds().remove(0).snapshot;
    let target = f.target(Some(FOLDER), Some(&token), None).unwrap().unwrap();
    let mut metadata = profile();
    metadata["_launcherBaseId"] = json!(VERSION);
    metadata["_launcherClientId"] = json!(VERSION);
    assert!(target.verify_client(&metadata, &f.root, PACK).is_err());
    metadata["_launcherPrivateClient"] = true.into();
    target.verify_client(&metadata, &f.root, PACK).unwrap();
    assert_eq!(fs::read(public).unwrap(), b"invalid");
    fs::write(private, b"invalid").unwrap();
    assert!(f.worlds().is_empty());
}

#[cfg(windows)]
#[test]
fn aurora_review_changes_during_reservation_prevent_spawn() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for cancel in [false, true] {
            let f = Fixture::new();
            let level = f.world(FOLDER, 1, VERSION);
            let target = f.target(Some(FOLDER), Some(&f.worlds()[0].snapshot), None).unwrap().unwrap();
            let state = std::sync::Arc::new(f.state);
            let task = state.control.reserve_launch(PACK, Some("aurora".into())).unwrap();
            state.control.claim_launch(&task, PACK, Some("aurora")).unwrap();
            assert!(state.control.activate(&task));
            let root = state.data_dir.join("running-games");
            let (shared, task_id) = (state.clone(), task.clone());
            crate::test_points::hook(&root, "game-reserved", move || {
                if cancel {
                    shared.control.cancel(&task_id);
                } else {
                    fs::remove_file(level).unwrap();
                }
            });
            let id = uuid::Uuid::new_v4().to_string();
            let result = state.control.start_game_checked(&task, |claim| {
                crate::game_launch::checked_reservation(&state, &id, || {
                    target.recheck()?;
                    claim()
                })
            }).await;
            let reason = if cancel { crate::downloads::CANCELLED } else { UNAVAILABLE };
            assert_eq!(result.unwrap_err(), reason);
            assert!(!root.join(format!("{id}.pending")).exists());
            state.control.finish(&task, Some(reason));
        }
    });
}
