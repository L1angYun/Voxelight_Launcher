use crate::{
    local_resources::{local_resource, read_local_mod_icon_blocking},
    models::Persisted, resource_search::extract_modrinth_loaders, resources::*,
};
use std::{fs, io::Write, path::{Path, PathBuf}};

fn with_jar(entries: &[(&str, &[u8])], verify: impl FnOnce(&Path, serde_json::Value)) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(format!("vx-mod-metadata-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(folder.join("mods")).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    let _cleanup = Cleanup(folder.clone());
    let path = folder.join("mods/fixture.jar");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, contents) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap();
    let file = local_resource(path.clone(), ResourceKind::Mod).unwrap().unwrap();
    verify(&path, serde_json::to_value(file).unwrap());
}

#[test]
fn local_mod_metadata_exposes_fabric_name_version_authors_and_safe_icon_reference() {
    with_jar(&[("fabric.mod.json", br#"{"id":"visible","name":"Visible Name","version":"3.1","authors":["Alice",{"name":"Bob"}],"icon":{"16":"assets/16.png","32":"assets/32.png"},"depends":{"minecraft":"*","fixture-api":">=1"}}"#)], |_, value| {
        assert_eq!(value["metadata"]["name"], "Visible Name");
        assert_eq!(value["metadata"]["version"], "3.1");
        assert_eq!(value["metadata"]["authors"], serde_json::json!(["Alice", "Bob"]));
        assert_eq!(value["metadata"]["dependencies"].as_array().unwrap().len(), 1);
        assert_eq!(value["metadata"]["dependencies"][0]["id"], "fixture-api");
        assert_eq!(value["metadata"]["hasIcon"], true);
        assert!(value["metadata"].get("icon").is_none());
    });
}

#[cfg(windows)]
#[test]
fn c6_metadata_is_retried_after_a_locked_jar_is_released() {
    use std::os::windows::fs::OpenOptionsExt;
    with_jar(&[("fabric.mod.json", br#"{"id":"locked","name":"Locked"}"#)], |path, _| {
        // A fresh copy so the earlier listing has not cached it.
        let copy = path.with_file_name("locked-copy.jar");
        fs::copy(path, &copy).unwrap();
        let stat = fs::symlink_metadata(&copy).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&copy).unwrap();
        assert!(crate::mod_metadata::cached_metadata(&copy, &stat).is_none());
        drop(lock);
        let unchanged = fs::symlink_metadata(&copy).unwrap();
        assert_eq!((unchanged.len(), unchanged.modified().unwrap()), (stat.len(), stat.modified().unwrap()));
        assert!(crate::mod_metadata::cached_metadata(&copy, &unchanged).is_some(),
            "a released JAR must be read again");
    });
}

#[test]
fn local_mod_metadata_supports_quilt_and_both_legacy_shapes() {
    with_jar(&[("quilt.mod.json", br#"{"quilt_loader":{"id":"quilt-demo","version":"4","metadata":{"name":"Quilt Demo","contributors":{"Ana":"Owner"}},"depends":["fixture-a",{"id":"fixture-b","versions":["1","2"],"optional":true}]}}"#)], |_, value| {
        assert_eq!(value["metadata"]["loader"], "quilt");
        assert_eq!(value["metadata"]["name"], "Quilt Demo");
        assert_eq!(value["metadata"]["dependencies"][1]["kind"], "optional");
    });
    for json in [r#"[{"modid":"demo","name":"Legacy"}]"#, r#"{"modListVersion":2,"modList":[{"modid":"demo","name":"Legacy"}]}"#] {
        with_jar(&[("mcmod.info", json.as_bytes())], |_, value| {
            assert_eq!(value["metadata"]["loader"], "legacyForge");
            assert_eq!(value["metadata"]["name"], "Legacy");
        });
    }
}

#[test]
fn c6_jar_version_placeholder_reads_only_the_main_manifest_section() {
    let forge = b"[[mods]]\nmodId='demo'\nversion='${file.jarVersion}'\n";
    let manifest = b"Manifest-Version: 1.0\r\nimplementation-version: 4.\r\n 2\r\n\r\nName: inner/\r\nImplementation-Version: 9\r\n";
    with_jar(&[("META-INF/mods.toml", forge), ("META-INF/MANIFEST.MF", manifest)], |_, value| {
        assert_eq!(value["metadata"]["version"], "4.2");
    });
    let entry_only = b"Manifest-Version: 1.0\r\n\r\nName: inner/\r\nImplementation-Version: 9\r\n";
    with_jar(&[("META-INF/mods.toml", forge), ("META-INF/MANIFEST.MF", entry_only)], |_, value| {
        assert_ne!(value["metadata"]["version"], "9", "an entry section's version is not the mod version");
    });
}

#[test]
fn local_mod_metadata_reads_forge_and_neoforge_toml_without_a_dependency() {
    let forge = ["[[mods]]", "modId='demo'", "version='${file.jarVersion}'", "displayName = 'Demo'", "description='''First", "Second'''", "authors=[\"Ana, Jr.\", 'Bob#',] # comment", "[[mods]]", "modId='other'", "[[dependencies.demo]]", "modId='fixture-a'", "mandatory=true", "versionRange='[1,2)'", "[[dependencies.demo]]", "modId='fixture-b'", "mandatory=false"].join("\n");
    let manifest = b"Manifest-Version: 1.0\r\nImplementation-Version: 3.5\r\n";
    with_jar(&[("META-INF/mods.toml", forge.as_bytes()), ("META-INF/MANIFEST.MF", manifest)], |_, value| {
        let meta = &value["metadata"];
        assert_eq!(meta["version"], "3.5");
        assert_eq!(meta["description"], "First\nSecond");
        assert_eq!(meta["authors"], serde_json::json!(["Ana, Jr.", "Bob#"]));
        assert_eq!(meta["additionalMods"], 1);
        assert_eq!(meta["dependencies"][0]["kind"], "required");
        assert_eq!(meta["dependencies"][1]["kind"], "optional");
    });
    let neo = b"[[mods]]\nmodId='demo'\n[[dependencies.demo]]\nmodId='fixture-a'\ntype='required'\n";
    with_jar(&[("META-INF/neoforge.mods.toml", neo)], |_, value| {
        assert_eq!(value["metadata"]["loader"], "neoforge");
        assert_eq!(value["metadata"]["dependencies"][0]["kind"], "required");
    });
}

#[test]
fn local_mod_metadata_keeps_file_rows_when_metadata_is_unusable() {
    let oversized = vec![b' '; 256 * 1024 + 1];
    for bytes in [b"incomplete json".as_slice(), oversized.as_slice()] {
        with_jar(&[("fabric.mod.json", bytes)], |_, value| {
            assert_eq!(value["name"], "fixture.jar");
            assert!(value.get("metadata").is_none());
        });
    }
    with_jar(&[("fabric.mod.json", br#"{"id":"demo","icon":"../x.png"}"#)], |_, value| {
        assert_eq!(value["metadata"]["hasIcon"], false);
    });
}

#[test]
fn local_mod_icon_uses_only_the_selected_game_root_and_a_safe_jar_basename() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aW9sAAAAASUVORK5CYII=";
    let image = STANDARD.decode(png).unwrap();
    with_jar(&[("fabric.mod.json", br#"{"id":"demo","icon":"assets/icon.png"}"#), ("assets/icon.png", &image)], |path, value| {
        let parent = path.parent().unwrap();
        let mut data = Persisted::default();
        data.config.game_directory = parent.parent().unwrap().to_string_lossy().into_owned();
        data.config.version_isolation = false;
        assert!(value["metadata"].get("icon").is_none());
        let read = |name| read_local_mod_icon_blocking(&data, "1.21.1", None, name);
        let expected_png = format!("data:image/png;base64,{png}");
        assert_eq!(read("fixture.jar").unwrap().as_deref(), Some(expected_png.as_str()));
        assert!(read("fixture.zip").unwrap().is_none());
        assert!(read("missing.jar").unwrap().is_none());
        assert!(read("../fixture.jar").is_err());
        assert!(read("C:\\fixture.jar").is_err());
        assert!(read("fixture.jar:stream").is_err());
        assert!(read_local_mod_icon_blocking(&data, "1.21.1", Some("unknown"), "fixture.jar").is_err());
        let disabled = parent.join("fixture.jar.disabled");
        fs::copy(path, &disabled).unwrap();
        assert_eq!(read("fixture.jar.disabled").unwrap().as_deref(), Some(expected_png.as_str()));
        let outside = parent.parent().unwrap().join("outside.jar");
        fs::copy(path, &outside).unwrap();
        let linked = parent.join("linked.jar");
        #[cfg(unix)]
        let made_link = std::os::unix::fs::symlink(&outside, &linked);
        #[cfg(windows)]
        let made_link = std::os::windows::fs::symlink_file(&outside, &linked);
        #[cfg(any(unix, windows))]
        if made_link.is_ok() {
            assert!(read("linked.jar").is_err());
        }
    });
}

#[test]
fn local_mod_icon_keeps_archive_limits_and_requires_a_bounded_png_header() {
    let metadata = br#"{"id":"demo","icon":"icon.png"}"#;
    let oversized_bytes = vec![0; 512 * 1024 + 1];
    let mut oversized_dimension = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    oversized_dimension.extend(1025_u32.to_be_bytes());
    oversized_dimension.extend(1_u32.to_be_bytes());
    for bad in [b"not a PNG".as_slice(), oversized_bytes.as_slice(), oversized_dimension.as_slice()] {
        with_jar(&[("fabric.mod.json", metadata), ("icon.png", bad)], |path, value| {
            assert_eq!(value["metadata"]["modId"], "demo");
            assert!(crate::mod_metadata::read_icon(path).is_none());
        });
    }
    with_jar(&[("fabric.mod.json", metadata), ("icon.png", b"not a PNG"), ("../outside.txt", b"outside")], |path, value| {
        assert_eq!(value["name"], "fixture.jar");
        assert!(value.get("metadata").is_none());
        assert!(crate::mod_metadata::read_icon(path).is_none());
    });
}

fn padded(bytes: &[u8], fill: u8, length: usize) -> Vec<u8> {
    let mut value = bytes.to_vec();
    value.resize(length, fill);
    value
}

#[test]
fn c6_metadata_limit_is_isolated_with_valid_json() {
    let limit = 256 * 1024;
    let at_limit = padded(br#"{"id":"demo"}"#, b' ', limit);
    with_jar(&[("fabric.mod.json", &at_limit)], |_, value| {
        assert_eq!(value["metadata"]["modId"], "demo", "valid JSON of exactly 256 KiB is read");
    });
    let over = padded(br#"{"id":"demo"}"#, b' ', limit + 1);
    with_jar(&[("fabric.mod.json", &over)], |_, value| {
        assert_eq!(value["name"], "fixture.jar");
        assert!(value.get("metadata").is_none(), "one byte over the limit is not read");
    });
}

#[test]
fn c6_icon_limit_is_isolated_with_valid_png() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aW9sAAAAASUVORK5CYII=")
        .unwrap();
    let metadata = br#"{"id":"demo","icon":"icon.png"}"#;
    let limit = 512 * 1024;
    let at_limit = padded(&png, 0, limit);
    with_jar(&[("fabric.mod.json", metadata), ("icon.png", &at_limit)], |path, _| {
        assert!(crate::mod_metadata::read_icon(path).is_some(), "a valid PNG of exactly 512 KiB is read");
    });
    let over = padded(&png, 0, limit + 1);
    with_jar(&[("fabric.mod.json", metadata), ("icon.png", &over)], |path, value| {
        assert_eq!(value["metadata"]["modId"], "demo");
        assert!(crate::mod_metadata::read_icon(path).is_none(), "one byte over the limit is not read");
    });
}

#[test]
fn c6_corrupt_jar_is_still_listed_without_metadata() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(format!("vx-corrupt-jar-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("broken.jar");
    fs::write(&path, b"this is not a zip archive").unwrap();
    let listed = local_resource(path.clone(), ResourceKind::Mod);
    let _ = fs::remove_dir_all(&folder);
    let value = serde_json::to_value(listed.unwrap().unwrap()).unwrap();
    assert_eq!(value["name"], "broken.jar");
    assert!(value.get("metadata").is_none());
}

#[test]
fn modrinth_search_extracts_unique_known_loaders_from_categories() {
    let categories = vec![
        "optimization".into(),
        "Fabric".into(),
        "neoforge".into(),
        "fabric".into(),
        "utility".into(),
        "Quilt".into(),
    ];
    assert_eq!(
        extract_modrinth_loaders(&categories),
        vec!["fabric", "neoforge", "quilt"]
    );
}
