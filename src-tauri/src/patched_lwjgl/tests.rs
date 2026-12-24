use crate::{patched_lwjgl::*, staging::StagingDirectory, storage::sha256_bytes};
use std::{fs, time::SystemTime};

fn data() -> StagingDirectory {
    StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/patched-lwjgl-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap()
}

#[test]
fn pinned_files_and_disclosed_builds_agree_with_hashes_json() {
    let dir = data();
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../third-party/lwjgl/hashes.json")).unwrap();
    let entries = manifest["versions"].as_array().unwrap();
    let json = serde_json::to_value(info(dir.path())).unwrap();
    assert_eq!(BUILDS.len(), 5);
    assert_eq!(BUILDS.len(), entries.len());
    assert_eq!(
        json["dataFolder"],
        dir.path().join("patched-lwjgl").to_str().unwrap()
    );
    assert_eq!(
        json["sourceUrl"],
        "https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl"
    );
    assert_eq!(json["versions"].as_array().unwrap().len(), 5);
    assert!(
        !dir.path().join("patched-lwjgl").exists(),
        "reading the explanation does not install DLLs"
    );
    for (index, (build, entry)) in BUILDS.iter().zip(entries).enumerate() {
        assert_eq!(entry["lwjgl"], build.version);
        assert_eq!(entry["coreJar"]["sha1"], build.core_sha1);
        assert_eq!(entry["nativesJar"]["sha1"], build.natives_sha1);
        assert_eq!(entry["original"]["entry"], build.entry);
        assert_eq!(entry["original"]["bytes"], build.original_size);
        assert_eq!(entry["original"]["sha256"], build.original_sha256);
        assert_eq!(entry["patched"]["sha256"], build.patched_sha256);
        assert_eq!(entry["patched"]["bytes"], build.bytes.len());
        assert_eq!(sha256_bytes(build.bytes), build.patched_sha256);
        assert_eq!(
            json["versions"][index],
            serde_json::json!({
                "version": entry["lwjgl"],
                "minecraft": entry["minecraft"],
                "originalSha256": entry["original"]["sha256"],
                "patchedSha256": entry["patched"]["sha256"]
            })
        );
    }
}

#[test]
fn every_build_gets_its_own_dll_notice_and_unchanged_licenses() {
    let dir = data();
    assert_eq!(BUILDS.len(), 5);
    for build in BUILDS {
        let dll = prepare(dir.path(), build).unwrap();
        let folder = dir.path().join("patched-lwjgl").join(build.version);
        assert_eq!(dll, folder.join("lwjgl.dll"));
        assert_eq!(fs::read(dll).unwrap(), build.bytes);
        let notice = fs::read_to_string(folder.join("NOTICE.txt")).unwrap();
        for required in [
            "Voxelight Launcher",
            "lwjgl.dll",
            build.version,
            "crash",
            &source_url(),
        ] {
            assert!(notice.contains(required), "{required}");
        }
        for name in ["LICENSE.md", "libffi_license.txt", "dyncall_license.txt"] {
            let original = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../third-party/lwjgl/licenses")
                .join(name);
            assert_eq!(fs::read(folder.join(name)).unwrap(), fs::read(original).unwrap());
        }
    }
}

#[test]
fn verifies_on_each_launch_and_repairs_only_missing_or_changed_files() {
    let dir = data();
    let build = &BUILDS[0];
    let dll = prepare(dir.path(), build).unwrap();
    let folder = dll.parent().unwrap();
    for file in fs::read_dir(folder).unwrap() {
        fs::File::options()
            .write(true)
            .open(file.unwrap().path())
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
    }
    assert_eq!(prepare(dir.path(), build).unwrap(), dll);
    for file in fs::read_dir(folder).unwrap() {
        assert_eq!(
            file.unwrap().metadata().unwrap().modified().unwrap(),
            SystemTime::UNIX_EPOCH
        );
    }
    let mut corrupt = build.bytes.to_vec();
    corrupt[0] ^= 1;
    fs::write(&dll, corrupt).unwrap();
    fs::write(folder.join("NOTICE.txt"), b"corrupt").unwrap();
    fs::remove_file(folder.join("LICENSE.md")).unwrap();
    assert_eq!(prepare(dir.path(), build).unwrap(), dll);
    assert_eq!(fs::read(&dll).unwrap(), build.bytes);
    assert!(fs::read_to_string(folder.join("NOTICE.txt"))
        .unwrap()
        .contains("lwjgl.dll"));
    assert_eq!(
        fs::read(folder.join("LICENSE.md")).unwrap(),
        include_bytes!("../../../third-party/lwjgl/licenses/LICENSE.md")
    );
    assert_eq!(
        fs::metadata(folder.join("libffi_license.txt"))
            .unwrap()
            .modified()
            .unwrap(),
        SystemTime::UNIX_EPOCH
    );
}

#[test]
fn refuses_a_dll_that_still_has_the_wrong_digest_after_replacement() {
    let dir = data();
    let bad = Build {
        patched_sha256: "wrong",
        ..BUILDS[0]
    };
    let dll = dir
        .path()
        .join("patched-lwjgl")
        .join(bad.version)
        .join("lwjgl.dll");
    fs::create_dir_all(dll.parent().unwrap()).unwrap();
    fs::write(&dll, b"stale").unwrap();
    let reason = prepare(dir.path(), &bad).unwrap_err();
    assert!(reason.contains("SHA-256"), "{reason}");
    assert_eq!(fs::read(dll).unwrap(), bad.bytes);
}

#[cfg(windows)]
#[test]
fn shares_an_in_use_dll_and_leaves_a_locked_stale_dll_intact() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = data();
    let build = &BUILDS[0];
    let dll = prepare(dir.path(), build).unwrap();
    let lock = || {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&dll)
            .unwrap()
    };
    let running = lock();
    assert_eq!(prepare(dir.path(), build).unwrap(), dll);
    drop(running);
    fs::write(&dll, b"old").unwrap();
    let _running = lock();
    assert!(prepare(dir.path(), build).is_err());
    assert_eq!(fs::read(&dll).unwrap(), b"old");
}

#[test]
fn refuses_unusable_data_directory_or_missing_disclosures() {
    let dir = data();
    let build = &BUILDS[0];
    let folder = dir.path().join("patched-lwjgl").join(build.version);
    fs::create_dir_all(folder.join("NOTICE.txt")).unwrap();
    assert!(prepare(dir.path(), build).is_err());
    assert!(prepare(Path::new("relative"), build).is_err());
    assert!(!folder.join("lwjgl.dll").exists());
}

#[test]
fn repair_replaces_the_stale_entry_without_overwriting_another_file() {
    let dir = data();
    let build = &BUILDS[0];
    let original = dir.path().join("other.dll");
    let dll = dir
        .path()
        .join("patched-lwjgl")
        .join(build.version)
        .join("lwjgl.dll");
    fs::create_dir_all(dll.parent().unwrap()).unwrap();
    fs::write(&original, b"other").unwrap();
    fs::hard_link(&original, &dll).unwrap();
    assert_eq!(prepare(dir.path(), build).unwrap(), dll);
    assert_ne!(fs::read(dll).unwrap(), b"other");
    assert_eq!(fs::read(original).unwrap(), b"other");
}
