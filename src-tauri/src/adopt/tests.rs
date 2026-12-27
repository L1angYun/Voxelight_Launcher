use crate::{
    adopt::*, disk_space::IMPORT_SPACE_RESERVE,
    errors::adopt::{SOURCE_NO_SPACE_PREFIX, SOURCE_UNAVAILABLE_PREFIX},
    game_folders::{OPENED_HANDLE_PATH, opened_handle_is_regular},
    models::Persisted,
};
use serde_json::json;

fn test_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/adopt-tests")
        .join(uuid::Uuid::new_v4().to_string())
}

fn cleanup(root: &Path) {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/adopt-tests");
    assert!(
        root.is_absolute() && root.starts_with(parent) && root.file_name().is_some(),
        "tests only delete their own fixture: {}",
        root.display()
    );
    let _ = fs::remove_dir_all(root);
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn write_json(path: &Path, value: &Value) {
    write(path, serde_json::to_vec_pretty(value).unwrap());
}

fn shown(path: &Path) -> String {
    crate::storage::display_profile_path(
        &crate::storage::configured_game_root(path).unwrap_or_else(|_| path.to_owned()),
    )
}

fn version_folder(game: &Path, id: &str) {
    let folder = game.join("versions").join(id);
    fs::create_dir_all(&folder).unwrap();
    if !folder.join(format!("{id}.json")).is_file() {
        write_json(&folder.join(format!("{id}.json")), &json!({ "id": id }));
    }
}

fn game_state(root: &Path) -> Arc<crate::state::LauncherState> {
    let game = root.join("game");
    fs::create_dir_all(&game).unwrap();
    game_state_with_game(root, &game)
}

fn game_state_with_game(root: &Path, game: &Path) -> Arc<crate::state::LauncherState> {
    let data = root.join("data");
    fs::create_dir_all(game).unwrap();
    fs::create_dir_all(&data).unwrap();
    let mut config = Config {
        game_directory: game.to_string_lossy().into_owned(),
        ..Config::default()
    };
    config.normalize_game_folders();
    Arc::new(crate::state::LauncherState::test_fixture(
        data,
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ))
}

fn fake_install(game: PathBuf, installed: String, loader: String, loader_version: String) -> impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> {
    move |deps| {
        let minecraft = deps.get("minecraft").unwrap().clone();
        version_folder(&game, &minecraft);
        if loader != "vanilla" {
            let folder = game.join("versions").join(&installed);
            fs::create_dir_all(&folder).unwrap();
            write_json(
                &folder.join(format!("{installed}.json")),
                &json!({
                    "id": installed,
                    "inheritsFrom": minecraft,
                    "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "launcherMetadata": { "loader": loader, "loaderVersion": loader_version },
                    "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{loader_version}") }]
                }),
            );
        }
        Ok((installed, loader, loader_version))
    }
}

fn install_vanilla(game: &Path) {
    crate::modpacks::set_import_install(fake_install(game.to_owned(), "1.21.1".into(), "vanilla".into(), String::new()));
}

fn install_fabric(game: &Path) -> String {
    let installed = "fabric-loader-0.16.9-1.21.1".to_owned();
    crate::modpacks::set_import_install(fake_install(game.to_owned(), installed.clone(), "fabric".into(), "0.16.9".into()));
    installed
}

#[derive(Debug, PartialEq, Eq)]
struct TreeEntry {
    relative: String,
    directory: bool,
    link: bool,
    size: u64,
    hash: String,
    modified_nanos: u128,
}

/// Content and modification time of every entry under `root`, without
/// following links. Comparing this before and after proves read-only access.
fn tree_digest(root: &Path) -> Vec<TreeEntry> {
    fn stamp(metadata: &fs::Metadata) -> u128 {
        metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    }
    fn walk(root: &Path, directory: &Path, out: &mut Vec<TreeEntry>) {
        let root_metadata = fs::symlink_metadata(root).unwrap();
        out.push(TreeEntry {
            relative: ".".into(),
            directory: true,
            link: false,
            size: 0,
            hash: String::new(),
            modified_nanos: stamp(&root_metadata),
        });
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let link = is_link_like(&metadata);
            if link {
                out.push(TreeEntry { relative, directory: false, link: true, size: 0, hash: String::new(), modified_nanos: stamp(&metadata) });
            } else if metadata.is_dir() {
                out.push(TreeEntry { relative: relative.clone(), directory: true, link: false, size: 0, hash: String::new(), modified_nanos: stamp(&metadata) });
                walk(root, &path, out);
            } else {
                out.push(TreeEntry {
                    relative,
                    directory: false,
                    link: false,
                    size: metadata.len(),
                    hash: crate::storage::sha256(&path).unwrap(),
                    modified_nanos: stamp(&metadata),
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort_by(|left, right| left.relative.cmp(&right.relative));
    out
}

fn prism_instance(root: &Path, with_data: bool) -> PathBuf {
    let instance = root.join("PrismLauncher/instances/Adopted Prism");
    write(&instance.join("instance.cfg"), b"InstanceType=OneSix\nname=Adopted Prism\n");
    write_json(
        &instance.join("mmc-pack.json"),
        &json!({
            "formatVersion": 1,
            "components": [
                { "uid": "net.minecraft", "version": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
            ]
        }),
    );
    if with_data {
        let data = instance.join(".minecraft");
        write(&data.join("mods/sodium.jar"), b"sodium");
        write(&data.join("config/settings.toml"), b"settings");
        write(&data.join("resourcepacks/pack.zip"), b"resource pack");
        write(&data.join("shaderpacks/shader.zip"), b"shader pack");
        write(&data.join("saves/World/level.dat"), b"world");
        write(&data.join("options.txt"), b"fov:0.5");
        write(&data.join("servers.dat"), b"servers");
        // Never copied: another launcher's own files and scratch data.
        write(&data.join("logs/latest.log"), b"log");
        write(&data.join("screenshots/shot.png"), b"png");
        write(&instance.join("instance.cfg.bak"), b"backup");
    }
    instance
}

#[test]
fn malformed_mmc_components_have_translatable_errors() {
    let root = test_root();
    let instance = prism_instance(&root, false);
    for (components, code) in [
        (json!([]), "modpack.missingGameVersion"),
        (json!([
            { "uid": "net.minecraft", "version": "1.21.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.16" },
            { "uid": "net.minecraftforge", "version": "52" }
        ]), "modpack.conflictingLoaders"),
    ] {
        write_json(&instance.join("mmc-pack.json"), &json!({ "formatVersion": 1, "components": components }));
        let error = classify_source(&instance, None).map_err(crate::errors::expected).unwrap_err();
        assert_eq!(error.code, code);
        assert!(error.params.is_empty());
    }
    cleanup(&root);
}

#[test]
fn unsupported_mmc_format_has_a_translatable_error_code() {
    let root = test_root();
    let instance = prism_instance(&root, false);
    write_json(&instance.join("mmc-pack.json"), &json!({ "formatVersion": 2 }));
    let error = classify_source(&instance, None).map_err(crate::errors::expected).unwrap_err();
    assert_eq!(error.code, "modpack.unsupportedMmcFormat");
    assert!(error.params.is_empty());
    cleanup(&root);
}

#[test]
fn classify_recognizes_every_supported_layout_and_the_game_folder() {
    let root = test_root();
    let prism = prism_instance(&root, true);
    let source = classify_source(&prism, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Prism);
    assert_eq!(source.label, "Adopted Prism");
    assert_eq!(source.game_version.as_deref(), Some("1.21.1"));
    assert_eq!(source.loader.as_deref(), Some("fabric"));
    assert_eq!(source.loader_version.as_deref(), Some("0.16.9"));
    assert_eq!(source.game_data_path, shown(&prism.join(".minecraft")));
    assert!(!source.requires_version);
    assert!(source.importable);

    let multimc = root.join("MultiMC/instances/Legacy");
    write(&multimc.join("instance.cfg"), b"name=Legacy\n");
    write_json(&multimc.join("mmc-pack.json"), &json!({
        "formatVersion": 1,
        "components": [{ "uid": "net.minecraft", "version": "1.20.1" }]
    }));
    write(&multimc.join("minecraft/mods/old.jar"), b"old");
    let source = classify_source(&multimc, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::MultiMc);
    assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
    assert_eq!(source.loader.as_deref(), Some("vanilla"));
    assert_eq!(source.game_data_path, shown(&multimc.join("minecraft")));

    let modrinth = root.join("ModrinthApp/profiles/Fabric World");
    write_json(&modrinth.join("profile.json"), &json!({
        "name": "Fabric World",
        "metadata": { "name": "Fabric World", "game_version": "1.20.1", "loader": "fabric", "loader_version": "0.15.11" }
    }));
    let source = classify_source(&modrinth, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Modrinth);
    assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
    assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
    assert!(!source.requires_version);

    // No metadata in profile.json: the app's SQLite has it, which this
    // launcher does not open, so the dialog must ask.
    let unknown = root.join("ModrinthApp/profiles/Database Only");
    write_json(&unknown.join("profile.json"), &json!({ "name": "Database Only" }));
    let source = classify_source(&unknown, None).unwrap();
    assert!(source.requires_version);
    assert!(source.importable);
    assert!(!source.empty);

    // Current Modrinth App (0.8+) writes no profile.json at all; the
    // profile folder must still be a copy import with a manual prompt.
    let current = root.join("ModrinthApp/profiles/Fabulously Optimized");
    write(&current.join("mods/sodium.jar"), b"sodium");
    write(&current.join("options.txt"), b"fov:0.5");
    let source = classify_source(&current, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Modrinth);
    assert_eq!(source.game_data_path, shown(&current));
    assert_eq!(source.path, shown(&current));
    assert!(source.requires_version, "the version and loader must be asked for");
    assert!(source.importable);
    assert!(!source.empty);

    // Legacy theseus stores the loader version as a whole object.
    let legacy = root.join("com.modrinth.theseus/profiles/Legacy Fabric");
    write_json(&legacy.join("profile.json"), &json!({
        "name": "Legacy Fabric",
        "metadata": {
            "game_version": "1.20.1",
            "loader": "fabric",
            "loader_version": { "id": "0.14.21", "url": "https://example.invalid", "stable": true }
        }
    }));
    let source = classify_source(&legacy, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Modrinth);
    assert_eq!(source.loader_version.as_deref(), Some("0.14.21"));
    assert!(!source.requires_version);

    // The caller sends only path back for a copy import.
    let source = classify_source(&prism.join(".minecraft"), None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Prism);
    assert_eq!(source.path, shown(&prism.join(".minecraft")));
    assert_eq!(source.label, "Adopted Prism");
    assert_eq!(source.game_data_path, shown(&prism.join(".minecraft")));

    let curse = root.join("curseforge/minecraft/Instances/Forge World");
    write_json(&curse.join("minecraftinstance.json"), &json!({
        "name": "Forge World",
        "gameVersion": "1.19.2",
        "baseModLoader": { "name": "forge-43.2.0", "forgeVersion": "43.2.0", "type": 1 }
    }));
    let source = classify_source(&curse, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Curseforge);
    assert_eq!(source.game_version.as_deref(), Some("1.19.2"));
    assert_eq!(source.loader.as_deref(), Some("forge"));
    assert_eq!(source.loader_version.as_deref(), Some("43.2.0"));

    // The real CurseForge Fabric shape: unique modloader key plus the
    // plain loader version in forgeVersion and a numeric type.
    let curse_fabric = root.join("curseforge/minecraft/Instances/Fabric World");
    write_json(&curse_fabric.join("minecraftinstance.json"), &json!({
        "name": "Fabric World",
        "gameVersion": "1.20.1",
        "baseModLoader": { "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 }
    }));
    let source = classify_source(&curse_fabric, None).unwrap();
    assert_eq!(source.loader.as_deref(), Some("fabric"));
    assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
    assert!(!source.requires_version);

    let curse_vanilla = root.join("curseforge/minecraft/Instances/Vanilla");
    write_json(&curse_vanilla.join("minecraftinstance.json"), &json!({
        "gameVersion": "1.21.4", "baseModLoader": null
    }));
    let source = classify_source(&curse_vanilla, None).unwrap();
    assert_eq!(source.loader.as_deref(), Some("vanilla"));
    assert!(!source.requires_version);

    let game = root.join("official/.minecraft");
    version_folder(&game, "1.21.1");
    let source = classify_source(&game, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::GameFolder);
    assert_eq!(source.version_count, 1);
    assert!(!source.importable);
    assert!(!source.empty);

    // The user picked the PCL installation folder, not its `.minecraft`.
    let pcl = root.join("PCL");
    write(&pcl.join("PCL.exe"), b"exe");
    version_folder(&pcl.join(".minecraft"), "1.20.1");
    let source = classify_source(&pcl, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::GameFolder);
    assert_eq!(source.path, shown(&pcl.join(".minecraft")));

    // Game data alone cannot distinguish a game root from an instance.
    let data_only = root.join("data-only");
    write(&data_only.join("mods/sodium.jar"), b"sodium");
    assert_eq!(classify_source(&data_only, None).unwrap_err(), SOURCE_UNSUPPORTED);

    let random = root.join("random");
    fs::create_dir_all(&random).unwrap();
    write(&random.join("notes.txt"), b"notes");
    assert_eq!(classify_source(&random, None).unwrap_err(), SOURCE_UNSUPPORTED);
    // An explicitly picked empty folder is still a new game folder.
    let empty = root.join("new-game-folder");
    fs::create_dir_all(&empty).unwrap();
    let source = classify_source(&empty, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::GameFolder);
    assert_eq!(source.version_count, 0);
    assert!(source.empty);
    assert_eq!(classify_source(&root.join("missing"), None).unwrap_err(), SOURCE_NOT_FOUND);
    cleanup(&root);
}

#[test]
fn classify_refuses_a_source_inside_the_launcher_data_folder() {
    let root = test_root();
    let state = game_state(&root);
    let inside = state.data_dir.join("import-me");
    write_json(&inside.join("minecraftinstance.json"), &json!({ "gameVersion": "1.21.1", "baseModLoader": null }));
    assert_eq!(
        classify_source(&inside, Some(&state.data_dir)).unwrap_err(),
        SOURCE_INSIDE_DATA
    );
    // A source that contains the data folder is refused too: copying it
    // would read the launcher's own files.
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    assert_eq!(
        classify_source(&root, Some(&state.data_dir)).unwrap_err(),
        SOURCE_INSIDE_DATA
    );
    cleanup(&root);
}

#[test]
fn unrecognized_instances_and_launcher_roots_are_not_game_folders() {
    let root = test_root();
    let atlauncher = root.join("ATLauncher/instances/Example");
    write_json(&atlauncher.join("instance.json"), &json!({ "name": "Example" }));
    fs::create_dir_all(atlauncher.join("mods")).unwrap();
    fs::create_dir_all(atlauncher.join("saves")).unwrap();
    let ftb = root.join(".ftba/instances/Example");
    fs::create_dir_all(ftb.join("mods")).unwrap();
    let generic_instance_data = root.join("custom-launcher/instances/Example/.minecraft");
    fs::create_dir_all(generic_instance_data.join("saves")).unwrap();
    let prism = root.join("PrismLauncher");
    write(&prism.join("prismlauncher.cfg"), b"fixture");
    for part in ["libraries", "assets", "logs"] {
        fs::create_dir(prism.join(part)).unwrap();
    }
    for path in [&atlauncher, &ftb, &generic_instance_data, &prism] {
        assert_eq!(classify_source(path, None).unwrap_err(), SOURCE_UNSUPPORTED);
        assert!(crate::path_grants::validate_game_folder_candidate(path).is_err());
    }
    // An explicitly chosen standalone game folder can live under a
    // directory named "instances" when it has real game profiles.
    let standalone = root.join("custom-launcher/instances/Standalone");
    version_folder(&standalone, "1.21.1");
    assert!(crate::path_grants::validate_game_folder_candidate(&standalone).is_ok());
    cleanup(&root);
}

#[test]
fn a_game_root_without_versions_is_accepted_by_an_explicit_pick() {
    let root = test_root();
    let pruned = root.join("Games/pruned");
    fs::create_dir_all(pruned.join("saves/World")).unwrap();
    fs::create_dir_all(pruned.join("libraries/org")).unwrap();
    write(&pruned.join("launcher_profiles.json"), b"{}");
    assert!(crate::path_grants::validate_game_folder_candidate(&pruned).is_ok());
    let source = classify_source(&pruned, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::GameFolder);
    assert_eq!(source.version_count, 0);
    assert!(!source.empty);
    assert!(!source.importable);
    // A folder the save step refuses stays unsupported.
    let photos = root.join("Pictures");
    write(&photos.join("holiday.jpg"), b"jpeg");
    assert!(crate::path_grants::validate_game_folder_candidate(&photos).is_err());
    assert_eq!(classify_source(&photos, None).unwrap_err(), SOURCE_UNSUPPORTED);
    // A launcher's own install folder is not a game folder either.
    let hmcl = root.join("HMCL");
    write(&hmcl.join("HMCL-3.6.exe"), b"exe");
    fs::create_dir_all(hmcl.join("logs")).unwrap();
    assert_eq!(classify_source(&hmcl, None).unwrap_err(), SOURCE_UNSUPPORTED);
    cleanup(&root);
}

#[test]
fn an_unrelated_app_db_does_not_turn_a_game_root_into_a_modrinth_profile() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    // An unrelated SQLite file grandparenting an ordinary game root.
    write(&root.join("app.db"), b"unrelated application database");
    let standalone = root.join("unrelated/game");
    version_folder(&standalone, "1.21.1");
    write(&standalone.join("mods/sodium.jar"), b"sodium");
    assert!(!modrinth_profile_location(&standalone));
    let source = classify_source(&standalone, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::GameFolder);
    // The native approval path validates the same classification.
    assert!(crate::path_grants::validate_game_folder_candidate(&standalone).is_ok());

    // A real Modrinth app keeps `app.db` beside its `profiles` folder and
    // is still refused as a writable game folder.
    let real = root.join("ModrinthApp/profiles/Real");
    write(&root.join("ModrinthApp/app.db"), b"modrinth database");
    write(&real.join("mods/sodium.jar"), b"sodium");
    assert!(modrinth_profile_location(&real));
    let source = classify_source(&real, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Modrinth);
    assert!(source.importable);
    assert_eq!(
        crate::path_grants::validate_game_folder_candidate(&real).unwrap_err().code,
        crate::errors::GAME_FOLDER_UNSUPPORTED
    );
    cleanup(&root);
}

#[test]
fn a_profile_json_beside_a_game_root_does_not_make_it_foreign() {
    let root = test_root();
    // A portable setup whose parent folder holds another tool's profile.json.
    write(&root.join("MC/profile.json"), b"{\"tool\":\"unrelated\"}");
    let game = root.join("MC/.minecraft");
    version_folder(&game, "1.21.1");
    assert!(!is_foreign_instance_tree(&game));
    assert_eq!(classify_source(&game, None).unwrap().kind, LauncherSourceKind::GameFolder);
    assert!(crate::path_grants::validate_game_folder_candidate(&game).is_ok());

    // The marker on the root itself still makes it a foreign profile.
    let legacy = root.join("Legacy Pack");
    version_folder(&legacy, "1.21.1");
    write(&legacy.join("profile.json"), b"{}");
    assert!(is_foreign_instance_tree(&legacy));
    cleanup(&root);
}

#[test]
fn forge_profiles_use_the_loader_version_without_the_game_prefix() {
    let root = test_root();
    let modrinth = root.join("com.modrinth.theseus/profiles/Forge");
    let curseforge = root.join("curseforge/Forge");
    write_json(&modrinth.join("profile.json"), &json!({
        "game_version": "1.20.1",
        "loader": "forge",
        "loader_version": { "id": "1.20.1-47.2.0" }
    }));
    write_json(&curseforge.join("minecraftinstance.json"), &json!({
        "gameVersion": "1.20.1",
        "baseModLoader": { "name": "forge-47.2.0", "forgeVersion": "1.20.1-47.2.0" }
    }));
    for path in [&modrinth, &curseforge] {
        let source = classify_source(path, None).unwrap();
        assert!(!source.requires_version);
        assert_eq!(source.loader.as_deref(), Some("forge"));
        assert_eq!(source.loader_version.as_deref(), Some("47.2.0"));
    }
    cleanup(&root);
}

#[test]
fn scan_finds_known_game_folders_and_instances_read_only_and_bounded() {
    let root = test_root();
    let appdata = root.join("appdata");
    let userprofile = root.join("user");
    // Official
    version_folder(&appdata.join(".minecraft"), "1.21.1");
    version_folder(&appdata.join(".minecraft"), "1.20.1");
    // TLauncher legacy and root
    version_folder(&appdata.join(".tlauncher/legacy/Minecraft/game"), "1.12.2");
    // HMCL's own folder and a `.minecraft` next to it
    version_folder(&appdata.join(".hmcl/.minecraft"), "1.16.5");
    // HMCL config names two more folders (legacy and current formats)
    let hmcl_legacy = root.join("hmcl-legacy");
    version_folder(&hmcl_legacy, "1.8.9");
    let hmcl_directories = root.join("hmcl-directories");
    version_folder(&hmcl_directories, "1.17.1");
    write_json(
        &appdata.join(".hmcl/hmcl.json"),
        &json!({ "gameDir": hmcl_legacy.to_string_lossy(), "gameDirType": 1 }),
    );
    write_json(
        &appdata.join(".hmcl/config/game-directories.json"),
        &json!({ "directories": [{ "id": "fixture", "path": hmcl_directories.to_string_lossy() }] }),
    );
    // A folder with versions but no JSON profile does not count.
    fs::create_dir_all(appdata.join(".hmcl/.minecraft/versions/broken")).unwrap();
    // Prism, Modrinth (both locations) and CurseForge instances
    let prism = prism_instance(&appdata, true);
    let modrinth = appdata.join("ModrinthApp/profiles/Modern");
    write_json(&modrinth.join("profile.json"), &json!({
        "metadata": { "name": "Modern", "game_version": "1.21.1", "loader": "fabric", "loader_version": "0.16.9" }
    }));
    let legacy_modrinth = appdata.join("com.modrinth.theseus/profiles/Ancient");
    write_json(&legacy_modrinth.join("profile.json"), &json!({ "name": "Ancient" }));
    // A current Modrinth App profile has no profile.json at all.
    let current_modrinth = appdata.join("ModrinthApp/profiles/Current");
    write(&current_modrinth.join("mods/current.jar"), b"current");
    let curse = userprofile.join("curseforge/minecraft/Instances/Curse");
    write_json(&curse.join("minecraftinstance.json"), &json!({
        "name": "Curse", "gameVersion": "1.18.2", "baseModLoader": { "name": "forge-40.1.0" }
    }));
    // Not a known location: never scanned.
    version_folder(&root.join("elsewhere/.minecraft"), "1.21.1");

    let before = tree_digest(&appdata);
    let before_user = tree_digest(&userprofile);
    let mut config = Config::default();
    config.game_directory = appdata.join(".minecraft").to_string_lossy().into_owned();
    config.normalize_game_folders();
    let known = KnownLocations { appdata: Some(appdata.clone()), userprofile: Some(userprofile.clone()) };
    let suggestions = scan_launcher_sources(&config, &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT);
    assert_eq!(before, tree_digest(&appdata), "the scan never writes to the source launchers");
    assert_eq!(before_user, tree_digest(&userprofile), "the scan never writes to the user profile");

    let paths: Vec<&str> = suggestions.iter().map(|entry| entry.source.path.as_str()).collect();
    let display = |path: &Path| shown(path);
    let official = display(&appdata.join(".minecraft"));
    let tlauncher = display(&appdata.join(".tlauncher/legacy/Minecraft/game"));
    let hmcl = display(&appdata.join(".hmcl/.minecraft"));
    let legacy = display(&hmcl_legacy);
    let directories = display(&hmcl_directories);
    let elsewhere = display(&root.join("elsewhere/.minecraft"));
    assert!(!paths.contains(&official.as_str()), "a configured folder is not suggested again");
    for wanted in [tlauncher.as_str(), hmcl.as_str(), legacy.as_str(), directories.as_str()] {
        let found = suggestions.iter().find(|entry| entry.source.path == wanted).unwrap_or_else(|| panic!("missing {wanted}: {paths:?}"));
        assert_eq!(found.source.kind, LauncherSourceKind::GameFolder);
        assert_eq!(found.source.version_count, 1, "{wanted}");
    }
    for unwanted in [elsewhere.as_str()] {
        assert!(!paths.contains(&unwanted), "only known locations are scanned");
    }
    let prism_entry = suggestions.iter().find(|entry| entry.source.path == display(&prism)).unwrap();
    assert_eq!(prism_entry.source.kind, LauncherSourceKind::Prism);
    assert_eq!(prism_entry.origin, "prism");
    assert_eq!(prism_entry.source.game_version.as_deref(), Some("1.21.1"));
    for wanted in [display(&modrinth), display(&legacy_modrinth), display(&curse)] {
        let found = suggestions.iter().find(|entry| entry.source.path == wanted).unwrap_or_else(|| panic!("missing {wanted}: {paths:?}"));
        assert!(found.source.importable);
    }
    let current_entry = suggestions
        .iter()
        .find(|entry| entry.source.path == display(&current_modrinth))
        .unwrap_or_else(|| panic!("current Modrinth profile missing: {paths:?}"));
    assert_eq!(current_entry.source.kind, LauncherSourceKind::Modrinth);
    assert!(current_entry.source.requires_version);
    assert!(current_entry.source.importable);
    // Dismissal hides one, and an expired deadline yields no suggestions.
    let mut dismissed = BTreeSet::new();
    dismissed.insert(suggestion_key(&hmcl_legacy));
    let after = scan_launcher_sources(&config, &known, &dismissed, Instant::now() + SCAN_TIME_LIMIT);
    assert!(!after.iter().any(|entry| entry.source.path == legacy));
    let expired = scan_launcher_sources(&config, &known, &BTreeSet::new(), Instant::now() - Duration::from_secs(1));
    assert!(expired.is_empty(), "the scan deadline bounds the work");
    assert_eq!(before, tree_digest(&appdata));
    cleanup(&root);
}

#[test]
fn scan_omits_an_instance_that_overlaps_a_configured_game_folder() {
    let root = test_root();
    let appdata = root.join("appdata");
    let source = prism_instance(&appdata, true);
    let known = KnownLocations { appdata: Some(appdata), userprofile: None };
    for game in [source.join(".minecraft"), source.parent().unwrap().to_owned()] {
        let config = Config {
            game_directory: shown(&game),
            ..Config::default()
        };
        let suggestions = scan_launcher_sources(
            &config, &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT,
        );
        assert!(!suggestions.iter().any(|entry| entry.source.path == shown(&source)));
    }
    cleanup(&root);
}

#[test]
fn discovered_folders_do_not_authorize_writes() {
    let root = test_root();
    let appdata = root.join("appdata");
    let game = appdata.join(".minecraft");
    version_folder(&game, "1.21.1");
    let instance = prism_instance(&appdata, true);
    let known = KnownLocations { appdata: Some(appdata), userprofile: None };
    let suggestions = scan_launcher_sources(
        &Config::default(), &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT,
    );
    assert!(suggestions.iter().any(|entry| entry.source.path == shown(&game)));
    let grants = PathGrants::default();
    grant_launcher_suggestions(&grants, &suggestions, "main").unwrap();
    assert!(grants.consume_labeled(PathUse::GameDirectory, &shown(&game), "main").is_err());
    assert!(grants.consume_labeled(PathUse::GameDirectory, &shown(&instance), "main").is_err());
    assert!(grants.consume_labeled(PathUse::LauncherSource, &shown(&instance), "main").is_ok());
    cleanup(&root);
}

#[test]
fn dismissed_suggestions_persist_in_the_launcher_data_folder_only() {
    let root = test_root();
    let state = game_state(&root);
    let source = prism_instance(&root, false);
    let key = suggestion_key(&source);
    let before = tree_digest(&source);
    dismiss_suggestion(&state.data_dir, &crate::storage::display_profile_path(&source)).unwrap();
    assert!(load_dismissed(&state.data_dir).contains(&key));
    assert_eq!(before, tree_digest(&source), "dismissing never writes the source");
    // Reloading the state file keeps the dismissal.
    let reloaded = load_dismissed(&state.data_dir);
    assert!(reloaded.contains(&suggestion_key(&source)));
    // Corrupt state is ignored instead of failing the whole scan.
    write(&state.data_dir.join(SOURCE_STATE_FILE), b"not json");
    assert!(load_dismissed(&state.data_dir).is_empty());
    cleanup(&root);
}

#[test]
fn concurrent_dismissals_are_all_saved() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let barrier = std::sync::Barrier::new(16);
    std::thread::scope(|scope| {
        for index in 0..16 {
            let root = &root;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                dismiss_suggestion(root, &format!("C:/test/source-{index}")).unwrap();
            });
        }
    });
    assert_eq!(load_dismissed(&root).len(), 16);
    cleanup(&root);
}

#[test]
fn failed_dismissal_removes_the_temporary_file() {
    let root = test_root();
    fs::create_dir_all(root.join(SOURCE_STATE_FILE)).unwrap();
    let failure = dismiss_suggestion(&root, "C:/test/source").unwrap_err();
    let error = crate::errors::expected(failure);
    assert_eq!(error.code, crate::errors::LAUNCHER_SOURCE_DISMISS_FAILED);
    let reason = error.params["reason"].as_str().unwrap();
    assert!(!reason.is_empty());
    assert!(!reason.contains(SOURCE_UNAVAILABLE_PREFIX), "{reason}");
    assert_eq!(crate::parts::file_count(&root), 1);
    cleanup(&root);
}

#[test]
fn sparse_import_is_isolated_even_without_a_registration() {
    let root = test_root();
    let state = game_state(&root);
    let game = root.join("game");
    let source = prism_instance(&root, false);
    let data = source.join(".minecraft");
    write(&game.join("saves/shared/level.dat"), b"shared");
    write(&data.join("servers.dat"), b"servers");
    fs::create_dir_all(data.join("mods")).unwrap();
    fs::create_dir_all(data.join("saves")).unwrap();
    install_fabric(&game);
    let result = block_on(import_launcher_source_inner(
        None, &state, &source, None, None, None, None,
    )).unwrap();
    let id = &result.instance.version_id;
    let (isolated, directory) = crate::instance_scan::decide_version_isolation(&game, id, false).unwrap();
    assert!(isolated);
    assert!(directory.join("mods").is_dir() && directory.join("saves").is_dir());
    assert_eq!(fs::read(directory.join("servers.dat")).unwrap(), b"servers");
    cleanup(&root);
}

#[test]
fn failed_data_folder_probe_does_not_fall_back_to_the_instance_root() {
    let root = test_root();
    assert_eq!(prism_data_root(&root).unwrap(), root);
    let error = prism_data_root(&root.join("invalid\0path")).unwrap_err();
    assert!(error.starts_with(SOURCE_UNAVAILABLE_PREFIX) && error.contains(".minecraft"), "{error}");
}

#[cfg(windows)]
#[test]
fn locked_source_file_stops_import_with_its_path_before_install() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = test_root();
    let state = game_state(&root);
    let source = prism_instance(&root, true);
    let path = source.join(".minecraft/servers.dat");
    let locked = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    crate::modpacks::set_import_install(|_| panic!("an unreadable source reached installation"));
    let error = block_on(import_launcher_source_inner(
        None, &state, &source, None, None, None, None,
    )).unwrap_err();
    assert!(error.starts_with(SOURCE_UNAVAILABLE_PREFIX) && error.contains("servers.dat"), "{error}");
    drop(locked);
    cleanup(&root);
}

#[test]
fn imported_name_keeps_semicolons_only_in_the_display_name() {
    let root = test_root();
    let state = game_state(&root);
    let source = prism_instance(&root, false);
    let game = root.join("game");
    fs::create_dir_all(game.join("versions/Pack-Old")).unwrap();
    install_fabric(&game);
    let result = block_on(import_launcher_source_inner(
        None, &state, &source, Some("Pack;Old".into()), None, None, None,
    )).unwrap();
    assert_eq!(result.instance.name, "Pack;Old");
    assert_eq!(result.instance.version_id, "Pack-Old-2");
    cleanup(&root);
}

#[test]
fn repeated_import_of_a_long_name_leaves_room_for_the_profile_and_suffix() {
    let root = test_root();
    let state = game_state(&root);
    let source = prism_instance(&root, false);
    let game = root.join("game");
    let name = "材".repeat(52);
    for suffix in ["", "-2"] {
        install_fabric(&game);
        let result = block_on(import_launcher_source_inner(
            None, &state, &source, Some(name.clone()), None, None, None,
        )).unwrap();
        assert_eq!(result.instance.name, name);
        let id = result.instance.version_id;
        assert!(id.starts_with('材') && id.ends_with(suffix), "{id}");
        let profile = format!("{id}.json");
        assert!(profile.len() <= 160 && game.join("versions").join(id).join(profile).is_file());
    }
    cleanup(&root);
}

#[test]
fn import_copies_the_picked_multimc_data_folder_when_both_exist() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let instance = prism_instance(&root, true);
    let picked = instance.join("minecraft");
    write(&picked.join("saves/World/level.dat"), b"picked");
    let inspected = classify_source(&picked, Some(&state.data_dir)).unwrap();
    assert_eq!(inspected.game_data_path, shown(&picked));
    install_fabric(&game);
    let result = block_on(import_launcher_source_inner(
        None, &state, Path::new(&inspected.path), None, None, None, None,
    )).unwrap();
    let folder = game.join("versions").join(result.instance.version_id);
    assert_eq!(fs::read(folder.join("saves/World/level.dat")).unwrap(), b"picked");
    assert_eq!(result.copied_files, 1);
    assert_eq!(inspected.path, shown(&picked));
    cleanup(&root);
}

#[test]
fn import_copies_only_game_data_and_never_changes_the_source() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, true);
    let before = tree_digest(&source);
    let installed = install_fabric(&game);
    let result = block_on(import_launcher_source_inner(
        None,
        &state,
        &source,
        None,
        None,
        None,
        None,
    ))
    .unwrap();
    assert_eq!(tree_digest(&source), before, "the source tree is untouched, including mtimes");
    assert_eq!(result.instance.version_id, "Adopted Prism");
    assert_eq!(result.instance.name, "Adopted Prism");
    assert_eq!(result.instance.loader, "fabric");
    assert_eq!(result.instance.loader_version, "0.16.9");
    assert_eq!(result.instance.game_folder, game.to_string_lossy());
    assert!(result.instance.isolated);
    assert_eq!(result.instance.derived_from.as_deref(), Some(installed.as_str()));
    assert_eq!(result.copied_files, 7);
    let folder = game.join("versions/Adopted Prism");
    for relative in [
        "mods/sodium.jar",
        "config/settings.toml",
        "resourcepacks/pack.zip",
        "shaderpacks/shader.zip",
        "saves/World/level.dat",
        "options.txt",
        "servers.dat",
    ] {
        assert!(folder.join(relative).is_file(), "{relative}");
    }
    assert!(!folder.join("logs").exists(), "logs are not part of the copy");
    assert!(!folder.join("screenshots").exists());
    assert!(!folder.join("instance.cfg").exists(), "the source launcher's files are not copied");
    assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"sodium");
    let profile: Value = serde_json::from_slice(&fs::read(folder.join("Adopted Prism.json")).unwrap()).unwrap();
    assert_eq!(profile["id"], "Adopted Prism");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    assert!(crate::instance_records::profile_is_owned(&state.snapshot().unwrap(), &folder.join("Adopted Prism.json")));
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    // The loader folder the fake install created is visible on disk but
    // hidden behind the imported instance in the list.
    assert_eq!(crate::instance_records::visible_instances(&state.snapshot().unwrap()).len(), 1);

    // Importing again gives a unique folder and leaves the first alone.
    install_vanilla(&game);
    let second = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
    assert_eq!(second.instance.version_id, "Adopted Prism-2");
    assert!(game.join("versions/Adopted Prism-2/mods/sodium.jar").is_file());
    assert_eq!(fs::read(game.join("versions/Adopted Prism/mods/sodium.jar")).unwrap(), b"sodium");
    assert_eq!(tree_digest(&source), before);
    cleanup(&root);
}

#[test]
fn import_skips_unsupported_names_and_keeps_the_other_files() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, true);
    let filename = format!("{}.zip", "\u{6750}".repeat(60));
    let relative = PathBuf::from("resourcepacks").join(filename);
    write(&source.join(".minecraft").join(&relative), b"long filename");
    let before = tree_digest(&source);
    install_fabric(&game);

    let result = block_on(import_launcher_source_inner(
        None, &state, &source, None, None, None, None,
    )).unwrap();
    let imported = game.join("versions").join(&result.instance.version_id);
    assert!(result.warnings.contains(&"unsupportedNamesSkipped".to_owned()));
    assert_eq!(fs::read(imported.join("resourcepacks/pack.zip")).unwrap(), b"resource pack");
    assert!(!imported.join(relative).exists());
    assert_eq!(tree_digest(&source), before);
    cleanup(&root);
}

#[test]
fn import_uses_the_requested_name_and_manual_modrinth_fields() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = root.join("ModrinthApp/profiles/Database Only");
    write_json(&source.join("profile.json"), &json!({ "name": "Database Only" }));
    write(&source.join("mods/a.jar"), b"a");
    // Without overrides the command asks for the version; nothing is copied.
    let error = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap_err();
    assert_eq!(error, SOURCE_REQUIRES_VERSION);
    assert!(!game.join("versions").exists() || fs::read_dir(game.join("versions")).unwrap().next().is_none());

    install_vanilla(&game);
    let result = block_on(import_launcher_source_inner(
        None,
        &state,
        &source,
        Some("Manual Import".into()),
        Some("1.21.1".into()),
        Some("vanilla".into()),
        None,
    ))
    .unwrap();
    assert_eq!(result.instance.version_id, "Manual Import");
    assert_eq!(result.instance.name, "Manual Import");
    assert_eq!(state.snapshot().unwrap().config.game_directory, game.to_string_lossy());
    assert_eq!(fs::read(game.join("versions/Manual Import/mods/a.jar")).unwrap(), b"a");
    cleanup(&root);
}

#[test]
fn import_never_follows_a_link_out_of_the_source() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, true);
    let outside = root.join("outside");
    write(&outside.join("mods/evil.jar"), b"outside bytes");
    let link = source.join(".minecraft/mods/linked");
    let linked = make_directory_link(&link, &outside);
    if !linked {
        // Creating a junction may be unavailable in a constrained runner;
        // classification still covers the normal case.
        cleanup(&root);
        return;
    }
    let before = tree_digest(&source);
    install_vanilla(&game);
    let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
    assert_eq!(tree_digest(&source), before);
    assert!(!game.join("versions/Adopted Prism/mods/evil.jar").exists());
    assert!(!game.join("versions/Adopted Prism/mods/linked").exists());
    assert_eq!(fs::read(outside.join("mods/evil.jar")).unwrap(), b"outside bytes");
    assert!(result.warnings.iter().any(|warning| warning == "linksSkipped"));
    cleanup(&root);
}

#[test]
fn import_reports_components_the_other_launcher_cannot_carry_over() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, false);
    write_json(
        &source.join("mmc-pack.json"),
        &json!({
            "formatVersion": 1,
            "components": [
                { "uid": "net.minecraft", "version": "1.21.1" },
                { "uid": "optifine", "version": "HD_U_I6" }
            ]
        }),
    );
    write(&source.join(".minecraft/mods/sodium.jar"), b"sodium");
    let before = tree_digest(&source);
    install_vanilla(&game);
    let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
    assert_eq!(tree_digest(&source), before);
    assert!(result.warnings.iter().any(|warning| warning == "unsupportedComponents"));
    cleanup(&root);
}

#[test]
fn an_install_root_on_or_inside_the_source_is_refused_before_any_write() {
    let root = test_root();
    let source = prism_instance(&root, true);
    let state = game_state_with_game(&root, &source);
    let before = tree_digest(&source);
    let error = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None))
        .unwrap_err();
    assert_eq!(error, "launcherSource.overlapsGameFolder");
    assert_eq!(tree_digest(&source), before, "the source tree was not written");
    assert!(!source.join("versions").exists(), "no client or loader was installed into the source");
    drop(state);

    // A picked Prism data folder refers to the enclosing instance. Writes
    // to a sibling folder inside that instance are also out of bounds.
    let sibling = source.join("other-game");
    let state = game_state_with_game(&root, &sibling);
    let before = tree_digest(&source);
    let error = block_on(import_launcher_source_inner(
        None, &state, &source.join(".minecraft"), None, None, None, None,
    ))
    .unwrap_err();
    assert_eq!(error, "launcherSource.overlapsGameFolder");
    assert_eq!(tree_digest(&source), before);
    cleanup(&root);
}

#[test]
fn a_file_swapped_for_a_link_after_inventory_is_refused_before_copying() {
    let root = test_root();
    let state = game_state(&root);
    let source = prism_instance(&root, true);
    let data = source.join(".minecraft");
    let inventory = inventory_source(&data, None).unwrap();
    let outside = root.join("outside.jar");
    write(&outside, b"outside bytes");
    let target = data.join("mods/sodium.jar");
    fs::remove_file(&target).unwrap();
    if !make_file_link(&target, &outside) {
        // File symlinks may require Developer Mode on Windows.
        cleanup(&root);
        return;
    }
    let stage = root.join("stage");
    fs::create_dir_all(&stage).unwrap();
    let progress = ImportProgress::new(None, "test");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime = runtime.enter();
    let error = copy_source_files(&state, &data, &stage, &inventory.files, inventory.bytes, &progress)
        .unwrap_err();
    assert_eq!(error, SOURCE_LINKS);
    assert!(!stage.join("mods/sodium.jar").exists(), "nothing from the link target may reach the stage");
    cleanup(&root);
}

#[test]
fn opening_a_link_as_a_regular_file_refuses_it() {
    let root = test_root();
    let outside_file = root.join("outside.jar");
    write(&outside_file, b"outside bytes");
    let file_link = root.join("file-link.jar");
    if make_file_link(&file_link, &outside_file) {
        // The link metadata is refused by the handle check itself, before
        // the platform-dependent open path is involved.
        let metadata = fs::symlink_metadata(&file_link).unwrap();
        assert!(is_link_like(&metadata), "the fixture must be the link, not its target");
        assert_eq!(opened_handle_is_regular(&metadata).unwrap_err(), SOURCE_LINKS);
        assert_eq!(open_regular(&file_link).unwrap_err(), SOURCE_LINKS);
    }
    let target_dir = root.join("directory");
    fs::create_dir(&target_dir).unwrap();
    assert!(open_regular(&target_dir).unwrap_err().starts_with(SOURCE_UNAVAILABLE_PREFIX));
    let directory_link = root.join("directory-link");
    assert!(make_directory_link(&directory_link, &target_dir));
    // Windows junctions are reparse points; Unix directory symlinks are
    // links too. The handle check refuses both, which keeps the Windows
    // junction case covered when file symlinks are unavailable.
    let metadata = fs::symlink_metadata(&directory_link).unwrap();
    assert!(is_link_like(&metadata), "a directory link is a link on every platform");
    assert_eq!(opened_handle_is_regular(&metadata).unwrap_err(), SOURCE_LINKS);
    assert_eq!(open_regular(&directory_link).unwrap_err(), SOURCE_LINKS);

    // Exercise the opened-handle check on every platform. The ordinary
    // path passes the Unix precheck, then the handle metadata is swapped
    // for the link so only the handle check can refuse it.
    let ordinary = root.join("ordinary.jar");
    write(&ordinary, b"ordinary bytes");
    OPENED_HANDLE_PATH.with(|slot| *slot.borrow_mut() = Some(directory_link.clone()));
    assert_eq!(open_regular(&ordinary).unwrap_err(), SOURCE_LINKS);
    cleanup(&root);
}

#[test]
fn a_consumed_source_grant_is_restored_after_a_failed_attempt() {
    let root = test_root();
    let source = prism_instance(&root, false);
    let path = shown(&source);
    let grants = PathGrants::default();
    grants.restore_labeled(PathUse::LauncherSource, PathBuf::from(&path), "main");
    let (purpose, resolved) = take_import_grant(&grants, &path, "main").unwrap();
    assert_eq!(purpose, PathUse::LauncherSource);
    // The first attempt used the grant.
    assert!(take_import_grant(&grants, &path, "main").is_err());
    // The failure path gives it back, and the retry is accepted.
    restore_import_grant(&grants, purpose, resolved, "main");
    assert_eq!(take_import_grant(&grants, &path, "main").unwrap().0, PathUse::LauncherSource);

    // A folder picked through the game-folder picker works too.
    let grants = PathGrants::default();
    grants.restore_labeled(PathUse::GameDirectory, PathBuf::from(&path), "main");
    assert_eq!(
        take_import_grant(&grants, &path, "main").unwrap().0,
        PathUse::GameDirectory
    );
    cleanup(&root);
}

#[test]
fn importing_without_a_live_source_grant_uses_native_confirmation() {
    let root = test_root();
    let source = prism_instance(&root, false);
    let path = shown(&source);
    let grants = PathGrants::default();

    let approved = block_on(authorize_import_path(
        &grants, &path, "main", async { Ok(resolve_root(&source).unwrap()) },
    ))
    .unwrap();
    assert_eq!(approved, (PathUse::LauncherSource, resolve_root(&source).unwrap()));
    let denied = block_on(authorize_import_path(&grants, &path, "main", async {
        Err(AppError::new("storage.pathAuthorizationRequired"))
    }));
    assert_eq!(denied.unwrap_err().code, "storage.pathAuthorizationRequired");

    grants.grant_launcher_sources(&[resolve_root(&source).unwrap()], "main").unwrap();
    let existing = block_on(authorize_import_path(
        &grants, &path, "main", async { panic!("an existing grant needs no native confirmation") },
    ))
    .unwrap();
    assert_eq!(existing, approved);
    cleanup(&root);
}

#[test]
fn automatic_scan_skips_a_linked_versions_directory() {
    let root = test_root();
    let game = root.join(".minecraft");
    let other = root.join("other");
    fs::create_dir_all(&game).unwrap();
    version_folder(&other, "1.21.1");
    if make_directory_link(&game.join("versions"), &other.join("versions")) {
        assert_eq!(count_version_folders(&other, Instant::now() + SCAN_TIME_LIMIT), 1);
        assert_eq!(count_version_folders(&game, Instant::now() + SCAN_TIME_LIMIT), 0);
    }
    cleanup(&root);
}

#[test]
fn automatic_scan_drops_network_paths_and_caps_hmcl_directories() {
    let root = test_root();
    #[cfg(windows)]
    {
        assert!(absolute_string(r"\\server\share\mc").is_none(), "UNC paths are not probed");
        assert!(absolute_string(r"\\?\UNC\server\share\mc").is_none(), "verbatim UNC paths are not probed");
        assert!(absolute_string(r"\\.\pipe\minecraft").is_none(), "device paths are not probed");
    }
    let local = root.join("local-game");
    fs::create_dir_all(&local).unwrap();
    assert_eq!(absolute_string(&local.to_string_lossy()), Some(local.clone()));

    let appdata = root.join("appdata");
    let mut directories = Vec::new();
    for index in 0..40 {
        let path = root.join(format!("hmcl-{index}"));
        fs::create_dir_all(&path).unwrap();
        let entry = json!({ "path": path.to_string_lossy() });
        directories.push(entry.clone());
        directories.push(entry);
    }
    write_json(
        &appdata.join(".hmcl/hmcl.json"),
        &json!({ "gameDirectories": directories }),
    );
    let found = hmcl_config_game_dirs(&appdata, Instant::now() + SCAN_TIME_LIMIT);
    assert!(found.len() <= MAX_HMCL_DIRECTORIES, "the config cannot add unbounded work");
    let unique: BTreeSet<String> = found.iter().map(|path| suggestion_key(path)).collect();
    assert_eq!(unique.len(), found.len(), "the collected paths are deduplicated");
    cleanup(&root);
}

fn make_file_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        return std::os::windows::fs::symlink_file(target, link).is_ok();
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn import_refuses_a_game_folder_and_a_source_in_the_data_folder() {
    let root = test_root();
    let state = game_state(&root);
    let game = root.join("ordinary-game");
    version_folder(&game, "1.21.1");
    let error = block_on(import_launcher_source_inner(None, &state, &game, None, None, None, None)).unwrap_err();
    assert_eq!(error, SOURCE_NOT_INSTANCE);

    let inside = state.data_dir.join("inside");
    write_json(&inside.join("minecraftinstance.json"), &json!({ "gameVersion": "1.21.1" }));
    let error = block_on(import_launcher_source_inner(None, &state, &inside, None, None, None, None)).unwrap_err();
    assert_eq!(error, SOURCE_INSIDE_DATA);
    cleanup(&root);
}

#[test]
fn free_space_shortfall_is_refused_before_a_copy() {
    let mib = 1024 * 1024;
    assert!(require_import_space(10 * mib, None).is_ok(), "unknown free space proceeds");
    assert!(require_import_space(10 * mib, Some(10 * mib + IMPORT_SPACE_RESERVE)).is_ok());
    let error = require_import_space(10 * mib, Some(10 * mib)).unwrap_err();
    let (needed, available) = error.strip_prefix(SOURCE_NO_SPACE_PREFIX).unwrap().split_once('\t').unwrap();
    assert!(needed.parse::<u64>().unwrap() > 10 * mib);
    assert_eq!(available, (10 * mib).to_string());
}

#[test]
fn curseforge_and_multimc_loaders_are_parsed_without_running_their_launcher() {
    for (name, kind, version) in [
        ("forge-43.2.0", "forge", Some("43.2.0")),
        ("fabric-0.15.11-1.20.1", "fabric", Some("0.15.11")),
        ("quilt-0.26.0-1.20.1", "quilt", Some("0.26.0")),
        ("neoforge-1.20.1-47.1.106", "neoforge", Some("47.1.106")),
        ("neoforge-21.1.133", "neoforge", Some("21.1.133")),
    ] {
        assert_eq!(
            curseforge_loader(&json!({ "name": name }), Some("1.20.1")),
            Some((kind.into(), version.map(str::to_owned)))
        );
    }
    assert_eq!(
        curseforge_loader(&json!({ "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 }), Some("1.20.1")),
        Some(("fabric".into(), Some("0.15.11".into())))
    );
    assert_eq!(
        curseforge_loader(&json!({ "name": "Unknown", "forgeVersion": "0.15.11", "type": 4 }), None),
        Some(("fabric".into(), Some("0.15.11".into())))
    );
    assert_eq!(
        curseforge_loader(&json!({ "type": 6 }), Some("1.20.1")),
        Some(("neoforge".into(), None))
    );
    assert_eq!(
        curseforge_loader(&Value::Null, None),
        Some(("vanilla".into(), None))
    );
    assert_eq!(curseforge_loader(&json!({ "name": "unknown" }), None), None);
}

#[test]
fn large_launcher_manifests_are_read_without_the_one_mib_cap() {
    let root = test_root();
    // Real CurseForge files carry an installedAddons record per mod and
    // routinely exceed 1 MiB. Unknown members must be skipped, not read.
    let mut installed = Vec::new();
    for index in 0..12_000 {
        installed.push(json!({
            "addonID": index,
            "installedFile": {
                "fileName": format!("mod-{index}.jar"),
                "fingerprint": index,
                "modules": [{ "foldername": "mods", "fingerprint": index }]
            }
        }));
    }
    let curse = root.join("curseforge/minecraft/Instances/Big");
    write_json(&curse.join("minecraftinstance.json"), &json!({
        "name": "Big Pack",
        "gameVersion": "1.20.1",
        "baseModLoader": { "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 },
        "installedAddons": installed
    }));
    let bytes = fs::metadata(curse.join("minecraftinstance.json")).unwrap().len();
    assert!(bytes > MAX_PROFILE_BYTES, "fixture must exceed the old cap ({bytes} bytes)");
    let source = classify_source(&curse, None).unwrap();
    assert_eq!(source.label, "Big Pack");
    assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
    assert!(!source.requires_version);

    let modrinth = root.join("ModrinthApp/profiles/Big Profile");
    write_json(&modrinth.join("profile.json"), &json!({
        "name": "Big Profile",
        "metadata": { "game_version": "1.20.1", "loader": "fabric", "loader_version": "0.15.11" },
        "projects": (0..12_000).map(|index| json!({ "id": format!("project-{index}"), "slug": "x".repeat(80) })).collect::<Vec<_>>()
    }));
    let bytes = fs::metadata(modrinth.join("profile.json")).unwrap().len();
    assert!(bytes > MAX_PROFILE_BYTES, "fixture must exceed the old cap ({bytes} bytes)");
    let source = classify_source(&modrinth, None).unwrap();
    assert_eq!(source.label, "Big Profile");
    assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
    cleanup(&root);
}

#[test]
fn a_malformed_or_oversized_manifest_falls_back_to_a_manual_import() {
    let root = test_root();
    let curse = root.join("curseforge/minecraft/Instances/Corrupt");
    write(&curse.join("minecraftinstance.json"), b"{ not json");
    let source = classify_source(&curse, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Curseforge);
    assert!(source.requires_version);
    assert!(source.importable);

    let modrinth = root.join("ModrinthApp/profiles/Corrupt");
    write(&modrinth.join("profile.json"), b"{ not json");
    let source = classify_source(&modrinth, None).unwrap();
    assert_eq!(source.kind, LauncherSourceKind::Modrinth);
    assert!(source.requires_version);
    assert!(source.importable);
    cleanup(&root);
}

fn make_directory_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        let status = std::process::Command::new("cmd")
            .arg("/D")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(shown(link))
            .arg(shown(target))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        return status.is_ok_and(|status| status.success());
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn a_source_reached_through_a_junction_is_resolved_before_it_is_read() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, true);
    let link = root.join("junction-to-fixture");
    if !make_directory_link(&link, &root) {
        cleanup(&root);
        return;
    }
    let via_link = link.join("PrismLauncher/instances/Adopted Prism");
    let before = tree_digest(&source);
    install_vanilla(&game);
    let result = block_on(import_launcher_source_inner(None, &state, &via_link, None, None, None, None)).unwrap();
    assert_eq!(result.instance.version_id, "Adopted Prism");
    assert_eq!(tree_digest(&source), before);
    assert!(game.join("versions/Adopted Prism/mods/sodium.jar").is_file());
    cleanup(&root);
}

#[test]
fn a_long_source_path_imports_without_being_truncated() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let mut deep = root.join("long");
    for index in 0..5 {
        deep = deep.join(format!("segment-{index}-{}", "x".repeat(40)));
    }
    let source = deep.join("PrismLauncher/instances/Adopted Prism");
    write(&source.join("instance.cfg"), b"name=Long\n");
    write_json(
        &source.join("mmc-pack.json"),
        &json!({
            "formatVersion": 1,
            "components": [{ "uid": "net.minecraft", "version": "1.21.1" }]
        }),
    );
    write(&source.join(".minecraft/mods/long.jar"), b"long");
    if source.to_string_lossy().chars().count() <= 260 {
        // The fixture is expected to exercise the long-path handling.
        assert!(source.to_string_lossy().chars().count() > 200);
    }
    install_vanilla(&game);
    let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
    assert_eq!(result.instance.version_id, "Long");
    assert!(game.join("versions/Long/mods/long.jar").is_file());
    cleanup(&root);
}

#[test]
fn a_second_profile_preserves_the_active_adoption_stage() {
    let root = test_root();
    let game = root.join("game");
    let observer = game_state_with_game(&root.join("other-profile"), &game);
    let mut copy = import_staging_directory(&game).unwrap();
    let path = copy.path().to_owned();
    fs::write(path.join("options.txt"), b"staged").unwrap();
    crate::staging::make_directory_old(&path);
    crate::pack_cleanup::cleanup_stale_pack_staging(&observer);
    assert_eq!(fs::read(path.join("options.txt")).unwrap(), b"staged");
    copy.preserve();
    drop(copy);
    crate::pack_cleanup::cleanup_stale_pack_staging(&observer);
    assert!(!path.exists());
    drop(observer);
    cleanup(&root);
}

#[test]
fn a_cancelled_import_leaves_no_instance_or_staging_folder() {
    let root = test_root();
    let state = game_state(&root);
    let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
    let source = prism_instance(&root, true);
    let before = tree_digest(&source);
    let task = state.control.begin("launcher-import", &source.to_string_lossy(), "Import").unwrap();
    state.control.cancel(&task);
    install_vanilla(&game);
    let error = block_on(import_launcher_source_inner(
        None,
        &state,
        &source,
        None,
        None,
        None,
        None,
    ))
    .unwrap_err();
    assert_eq!(error, crate::downloads::CANCELLED);
    assert!(state.snapshot().unwrap().instances.is_empty());
    assert!(!game.join("versions/Adopted Prism").exists());
    let staging = game.join(crate::pack_staging::PACK_STAGING_DIRECTORY);
    assert!(
        !staging.exists() || fs::read_dir(&staging).unwrap().next().is_none(),
        "a cancelled import leaves no staging folder"
    );
    assert_eq!(tree_digest(&source), before);
    cleanup(&root);
}

#[test]
fn scan_and_import_commands_are_bounded_and_hold_the_operation_lock() {
    // Normalise line endings: a checkout may use CRLF, and the splits below look for LF.
    let source_text = include_str!("../adopt.rs").replace("\r\n", "\n");
    let source = source_text.as_str();
    let (_, scan) = source.split_once("pub async fn list_launcher_sources(").unwrap();
    let (scan, _) = scan.split_once("\n}").unwrap();
    assert!(scan.contains("spawn_blocking"), "the scan runs off the UI thread");
    assert!(scan.contains("Instant::now() + SCAN_TIME_LIMIT"), "the scan is time limited");
    // Instance classification shares the scan's deadline instead of
    // starting a fresh two-second budget for every candidate.
    let scan_loop = source.split_once("pub(crate) fn scan_launcher_sources(").unwrap().1;
    assert!(scan_loop.contains("classify_resolved(&root, deadline)"));
    assert!(scan_loop.contains("if already_listed(&root)"));
    let (_, import) = source.split_once("pub async fn import_launcher_instance(").unwrap();
    let (import, _) = import.split_once("\n}").unwrap();
    let lock = import.find("state.operation.lock().await").expect("the import holds the operation lock");
    let begin = import.find(".begin(").expect("the import joins the downloads queue");
    assert!(lock < begin);
    assert!(import.contains("import_launcher_source_inner("));
    // A failed attempt gives the source grant back so the same choice can
    // be retried without closing and reopening the dialog.
    let restore = import.find("restore_import_grant(&grants, purpose, resolved").expect("a failure restores the grant");
    let finish = import.find("result.map_err(crate::errors::expected)").unwrap();
    assert!(restore < finish);

    // The overlap refusal happens before create_dir_all/install, and the
    // free-space check runs again after the install.
    let (_, body) = source.split_once("pub(crate) async fn import_launcher_source_inner(").unwrap();
    let (body, _) = body.split_once("\n}\n\nfn publish_import_stage").unwrap();
    let overlap = body.find("path_within(&root, &source_root)").expect("an early overlap refusal");
    let create = body.find("create_dir_all(&versions)").expect("the versions folder is created");
    assert!(overlap < create);
    let install = body.find("install_dependencies").expect("the loader install");
    let second_space = body.rfind("require_import_space").expect("space is measured again");
    assert!(second_space > install, "free space is measured after the install");
}

#[test]
fn aurora_interrupted_launcher_copy_avoids_shared_settings_and_missing_parents() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = game_state(holder.path());
    let config = state.snapshot().unwrap().config;
    let game = PathBuf::from(&config.game_directory);
    let source = prism_instance(holder.path(), true);
    let mut old = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", &game, &config.game_directory, "vanilla", "",
    ).unwrap();
    old.hidden = true;
    old.isolated = false;
    old.folder_missing_since = Some(chrono::Utc::now().to_rfc3339());
    let mut child = old.clone();
    child.kind = "managed".into();
    child.id = "Aurora-child".into();
    child.hidden = false;
    child.folder_missing_since = None;
    child.derived_from = Some("Aurora-2".into());
    state.update(|data| { data.instances.extend([old, child]); Ok(()) }).unwrap();
    let before = state.snapshot().unwrap().instances;
    install_fabric(&game);
    block_on(import_launcher_source_inner(
        None, &state, &source, Some("Aurora".into()), None, None, None,
    )).unwrap();
    // Model the state after publication but before registration reached disk.
    state.update(|data| { data.instances = before; Ok(()) }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let data = state.snapshot().unwrap();
    let copy = data.instances.iter().find(|item| item.version_id == "Aurora-3").expect("fresh folder");
    assert!(copy.isolated && !copy.hidden);
    assert_eq!(Path::new(&copy.game_directory), game.join("versions/Aurora-3"));
    assert!(Path::new(&copy.game_directory).join("mods/sodium.jar").is_file());
}
