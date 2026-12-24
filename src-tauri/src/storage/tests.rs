use crate::{sources::trusted_url, storage::*};

#[test]
fn an_emptied_folder_goes_once_its_last_file_does_and_a_full_one_stays() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/storage-tests").join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let (emptied, full) = (root.path().join("emptied"), root.path().join("full"));
    for folder in [&emptied, &full] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("file"), b"x").unwrap();
    }
    let last = emptied.join("file");
    let leaving = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::remove_file(last).unwrap();
    });
    remove_emptied_dir(&emptied).unwrap();
    leaving.join().unwrap();
    assert!(!emptied.exists());
    assert!(remove_emptied_dir(&full).is_err());
    assert!(full.join("file").is_file());
}

#[test]
fn java_offline_uuid_matches_name_uuid_from_bytes() {
    assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
}

#[test]
fn paths_and_hosts_reject_traversal_and_windows_devices() {
    let root = Path::new("sandbox");
    for path in [
        "../escape",
        "/absolute",
        "C:/escape",
        "foo\\bar",
        "CON",
        "sub/NUL.txt",
        "foo/../bar",
    ] {
        assert!(safe_join(root, path).is_err(), "{path}");
    }
    assert!(safe_join(root, "libraries/org/lwjgl/3.3.3/test.jar").is_ok());
    assert!(trusted_url("https://libraries.minecraft.net/a.jar").is_ok());
    assert!(trusted_url("https://minecraft.net.evil.example/a.jar").is_err());
    assert!(trusted_url("http://libraries.minecraft.net/a.jar").is_err());
}

#[test]
fn relative_paths_and_process_paths_agree_on_windows_device_stems() {
    let root = Path::new("sandbox");
    #[cfg(windows)]
    let extended = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    for name in [
        "NuL .txt", "conIn$.jar", "CONOUT$.x.y", "COM¹.jar", "com²", "COM³ .jar",
        "Lpt¹", "lpt².cfg", "LPT³.jar", "prn  .zip",
    ] {
        assert!(validate_id(name).is_err(), "{name}");
        assert!(safe_join(root, &format!("mods/{name}")).is_err(), "{name}");
        assert!(safe_join(root, &format!("mods/{name}/file.jar")).is_err(), "{name}");
        #[cfg(windows)]
        assert!(to_process_path(&extended.join(name)).is_err(), "{name}");
    }
    for name in ["COM10.jar", "LPT0.cfg", "COM¹extra", "NULs.txt", ".CON", "mod .jar"] {
        assert!(safe_join(root, &format!("mods/{name}")).is_ok(), "{name}");
        #[cfg(windows)]
        assert!(to_process_path(&extended.join(name)).is_ok(), "{name}");
    }
}

#[cfg(windows)]
#[test]
fn long_plain_process_paths_stay_usable() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("long-process-path-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let mut folder = holder.path().join("game");
    while folder.to_string_lossy().len() < 300 {
        folder = folder.join("abcdefghijklmnopqrstuvwxyz012345");
    }
    fs::create_dir_all(&folder).unwrap();
    let java = folder.join("javaw.exe");
    fs::write(&java, b"fixture").unwrap();
    let verbatim = java.canonicalize().unwrap();
    assert!(verbatim.to_string_lossy().starts_with(r"\\?\"), "{}", verbatim.display());
    let process = to_process_path(&verbatim).unwrap();
    assert!(!process.to_string_lossy().starts_with(r"\\?\"));
    assert!(process.to_string_lossy().len() > 260, "{}", process.display());
    assert!(fs::metadata(&process).is_ok_and(|metadata| metadata.is_file()));
    let stored = display_profile_path(&verbatim);
    assert_eq!(to_process_path(Path::new(&stored)).unwrap(), process);
    assert_eq!(process_path_text(Path::new(&stored)).unwrap(), process.to_string_lossy());
}
