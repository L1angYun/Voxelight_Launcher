
use super::*;

#[test]
fn game_folders_refuse_nesting_and_the_launcher_data_directory() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let outer = holder.path().join("outer");
    let inner = outer.join("inner");
    let other = holder.path().join("other");
    let data = holder.path().join("data");
    for path in [&outer, &inner, &other, &data] {
        fs::create_dir_all(path).unwrap();
    }
    fs::create_dir_all(outer.join("versions")).unwrap();
    let roots = |values: &[&Path]| values.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let nested = validate_game_folder_layout(&roots(&[&outer, &inner]), &data).unwrap_err();
    assert_eq!(nested.code, crate::errors::GAME_FOLDER_NESTED);
    assert_eq!(nested.params["outer"], outer.to_string_lossy().as_ref());
    let deeper = validate_game_folder_layout(
        &roots(&[&outer, &data.join("game")]),
        &data,
    )
    .unwrap_err();
    assert_eq!(deeper.code, crate::errors::GAME_FOLDER_DATA_DIRECTORY);
    let same = validate_game_folder_layout(&roots(&[&data]), &data).unwrap_err();
    assert_eq!(same.code, crate::errors::GAME_FOLDER_DATA_DIRECTORY);
    validate_game_folder_layout(&roots(&[&outer, &other]), &data).unwrap();
    validate_game_folder_layout(&roots(&[&holder.path().join("beside-data")]), &data).unwrap();
}

#[test]
fn a_game_folder_candidate_must_hold_versions_be_empty_or_look_like_one() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let empty = holder.path().join("empty");
    let with_versions = holder.path().join("with-versions");
    let with_saves = holder.path().join("with-saves");
    let random = holder.path().join("random");
    for path in [&empty, &with_versions, &with_saves, &random] {
        fs::create_dir_all(path).unwrap();
    }
    fs::create_dir_all(with_versions.join("versions")).unwrap();
    fs::create_dir_all(with_saves.join("saves")).unwrap();
    fs::write(random.join("report.docx"), b"not a game").unwrap();
    validate_game_folder_candidate(&empty).unwrap();
    validate_game_folder_candidate(&with_versions).unwrap();
    validate_game_folder_candidate(&with_saves).unwrap();
    let refused = validate_game_folder_candidate(&random).unwrap_err();
    assert_eq!(refused.code, crate::errors::GAME_FOLDER_UNSUPPORTED);
    assert_eq!(refused.params["folder"], random.to_string_lossy().as_ref());
}

#[test]
fn a_relocated_legacy_modrinth_profile_is_refused_as_a_writable_game_folder() {
    let holder = crate::instances::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    // Moved out of a `profiles` directory: inspection still recognizes it
    // by profile.json, so the writable check must refuse it too.
    let profile = holder.path().join("relocated/Legacy Pack");
    fs::create_dir_all(profile.join("mods")).unwrap();
    fs::create_dir_all(profile.join("versions/1.21.1")).unwrap();
    fs::write(profile.join("mods/sodium.jar"), b"sodium").unwrap();
    fs::write(profile.join("profile.json"), b"{\"name\":\"Legacy Pack\"}").unwrap();

    let source = crate::adopt::classify_source(&profile, None).unwrap();
    assert_eq!(source.kind, crate::adopt::LauncherSourceKind::Modrinth);
    assert!(source.importable, "inspection classifies it as a copy source");
    let refused = validate_game_folder_candidate(&profile).unwrap_err();
    assert_eq!(refused.code, crate::errors::GAME_FOLDER_UNSUPPORTED);
    assert_eq!(refused.params["folder"], profile.to_string_lossy().as_ref());
}
