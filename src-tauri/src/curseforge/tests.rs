use crate::{
    curseforge::*,
    curseforge_api::{Author, FileIndex, Links, loader_code},
    curseforge_fingerprint as fingerprint,
    curseforge_packs::{CfSession, manifest_files},
    curseforge_projects::{apply_loader_compatibility, curseforge_details, curseforge_source, curseforge_version},
    curseforge_search::{curseforge_search_query, extract_cf_search_loaders},
    errors::expected,
    parts::range_server::{RangeServer, Scripted},
    resource_targets::ManualReason,
};
use std::time::Instant;

thread_local! {
    pub(super) static CHANGE_REPLACEMENT: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

#[test]
fn update_rechecks_the_staged_replacement_before_commit() {
    let changes: [fn(&Path); 4] = [
        |next| fs::remove_file(next.join("example.jar.disabled")).unwrap(),
        |next| fs::rename(next.join("example.jar.disabled"), next.join("example.jar")).unwrap(),
        |next| fs::write(next.join("example.jar.disabled"), b"ab").unwrap(),
        |next| fs::write(next.join("example.jar.disabled"), b"xyz").unwrap(),
    ];
    for change in changes {
        let (folder, state) = u27_state();
        let directory = folder.path().join("mods");
        fs::create_dir(&directory).unwrap();
        let name = "old.jar.disabled".to_owned();
        fs::write(directory.join(&name), b"old").unwrap();
        let current = LocalFile {
            sha1: file_hashes(&directory.join(&name)).unwrap().0,
            name, enabled: false, fingerprint: 0, size: 3,
        };
        let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"abc", "\"a\"")]);
        let mut file = example();
        let port = cdn.address.parse::<std::net::SocketAddr>().unwrap().port();
        file.download_url = Some(format!("http://mediafilez.forgecdn.net:{port}/example.jar"));
        CHANGE_REPLACEMENT.set(Some(change));
        let result = run_api(&cdn, replace_with_file(
            &Arc::new(state), &directory, ResourceKind::Mod, &project, &file, &current, false,
        ));
        assert_eq!(cdn.count(), 1);
        assert!(CHANGE_REPLACEMENT.take().is_none());
        assert!(result.is_err(), "changed replacement committed");
        assert_eq!(fs::read(directory.join(&current.name)).unwrap(), b"old");
        assert_eq!(crate::parts::file_count(&directory), 1);
    }
}

#[test]
fn update_scan_keeps_mixed_case_disabled_files() {
    let folder = c9_folder();
    let name = "Example.jar.DiSABLED";
    fs::write(folder.path().join(name), b"abc").unwrap();
    assert_eq!(candidate_names(folder.path(), ResourceKind::Mod, &HashSet::new()), [(name.into(), false)]);
}

fn api_answer(data: serde_json::Value) -> Scripted {
    Scripted::ok(serde_json::json!({ "data": data }).to_string().as_bytes(), "\"j\"")
}

fn run_api<T>(api: &RangeServer, request: impl std::future::Future<Output = T>) -> T {
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| {
        *endpoints.borrow_mut() = Some(crate::modrinth_api::TestEndpoints {
            modrinth_api: String::new(),
            curseforge_api: format!("http://{}", api.address),
            cdn: api.address.parse().unwrap(),
            prepared_version: None,
        })
    });
    let result = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(request);
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    result
}

#[test]
fn curseforge_connect_authentication_is_not_retried() {
    let proxy = RangeServer::repeating(vec![Scripted::status(407)]);
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
        .build().unwrap();
    let result = tauri::async_runtime::block_on(api::<serde_json::Value>(
        &client, "fixture-key", "mods/proxy-fixture", &[],
    ));
    assert_eq!(result.unwrap_err(), "proxy.authentication");
    assert_eq!(proxy.count(), 1);
}

#[test]
fn discover_lists_only_available_client_files_before_pagination() {
    let project: Project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let mut server = example();
    server.is_server_pack = true;
    let mut other = example();
    other.game_id = 999;
    let mut manual = example();
    manual.id = 4567;
    manual.download_url = None;
    let mut files = vec![server; crate::resource_catalog::PROJECT_VERSION_PAGE];
    files.extend([other, manual]);
    let details = curseforge_details(project, files, "mod", "1.21.1");
    assert_eq!(details.versions.len(), 1);
    assert_eq!(details.versions[0].id, "4567");
}

#[test]
fn cached_incompatible_mod_blocks_a_shader_without_project_class_metadata() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mods = folder.path().join("mods");
    fs::create_dir(&mods).unwrap();
    let local = |id: u64, name: &str, bytes: &[u8]| {
        fs::write(mods.join(name), bytes).unwrap();
        let mut file = u27_file(Some(U27_CDN));
        file["id"] = (id + 1000).into();
        file["modId"] = id.into();
        file["fileName"] = name.into();
        file["fileFingerprint"] = fingerprint::fingerprint_bytes(bytes).into();
        file["hashes"] = serde_json::json!([{"algo": 1, "value": format!("{:x}", Sha1::digest(bytes))}]);
        serde_json::json!({"id": id, "file": file})
    };
    let matches = api_answer(serde_json::json!({"exactMatches": [
        local(789, "required.jar", b"abc"), local(999, "conflict.jar", b"xyz"),
    ]}));
    let mut project: Project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    project.class_id = Some(6552);
    let mut shader = example();
    shader.file_name = "shader.zip".into();
    shader.dependencies.push(Dependency { mod_id: 999, relation_type: 5 });
    let mut required = u27_project(Some(true), None);
    required["id"] = 789.into();
    let mut unknown = u27_project(Some(true), None);
    unknown["id"] = 999.into();
    unknown["classId"] = serde_json::Value::Null;

    for metadata in [api_answer(unknown), Scripted::status(404)] {
        let api = RangeServer::new(vec![api_answer(required.clone()), matches.clone(), metadata]);
        let result = run_api(&api, prepare_install(
            &state, &client, "fixture-key", &project, &shader, Some(&folder.path().join("shaderpacks")),
            "1.21.1", None, Some("fabric"), ResourceKind::Shader, "shader",
        ));
        let error = expected(result.err().expect("the required mod scan already identified the conflict"));
        assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
        assert!(error.params["project"].as_str().unwrap().contains("conflict.jar"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/fingerprints/432"));
        assert_eq!(api.count(), 3, "one shared fingerprint scan and one lookup per label");
    }
}

#[test]
fn shader_planning_waits_for_parked_mods_before_checking_conflicts() {
    let (folder, state) = u27_state();
    let game = folder.path();
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = game.join(".launcher-resource-history/mods").join(&id);
    let before = transaction.join("before");
    fs::create_dir_all(&before).unwrap();
    fs::write(before.join("conflict.jar"), b"abc").unwrap();
    fs::create_dir(transaction.join("next")).unwrap();
    fs::write(transaction.join("journal.json"), serde_json::json!({
        "id": id, "name": "Fixture", "createdAt": "2026-01-01T00:00:00Z",
        "status": "parking", "directory": game.join("mods"), "projects": [],
        "beforeExists": true, "before": crate::file_inventory::collect_files(&before).unwrap(), "after": []
    }).to_string()).unwrap();
    let client = api_client(&state).unwrap();
    let api = RangeServer::new(Vec::new());
    let mut project: Project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    project.class_id = Some(6552);
    let mut shader = example();
    shader.file_name = "shader.zip".into();
    shader.dependencies = vec![Dependency { mod_id: 999, relation_type: 5 }];
    let install = run_api(&api, prepare_install(
        &state, &client, "fixture-key", &project, &shader, Some(&game.join("shaderpacks")),
        "1.21.1", None, Some("fabric"), ResourceKind::Shader, "shader",
    ));
    assert_eq!(install.err().as_deref(), Some(crate::errors::RESOURCE_RECOVERY_REQUIRED));
    let update = run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &shader, game, "1.21.1", Some("fabric"), None,
    ));
    assert_eq!(update.err().as_deref(), Some(crate::errors::RESOURCE_RECOVERY_REQUIRED));
    assert_eq!(api.count(), 0);
}

#[test]
fn many_incompatible_projects_need_no_lookups_in_an_empty_instance() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let mut file = example();
    file.dependencies = (1000..1080).map(|mod_id| Dependency { mod_id, relation_type: 5 }).collect();
    // Stop at the first unexpected lookup rather than waiting out the pacer.
    let api = RangeServer::new(vec![Scripted::status(403)]);
    let result = run_api(&api, prepare_install(
        &state, &client, "fixture-key", &project, &file, Some(&folder.path().join("mods")),
        "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod",
    ));
    assert_eq!(api.count(), 0, "no installed files can conflict");
    result.unwrap();
}

#[test]
fn curseforge_rejects_duplicate_destinations_during_planning() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let mut dependency = u27_project(Some(true), None);
    dependency["id"] = 789.into();
    let mut file = u27_file(Some(U27_CDN));
    file["id"] = 457.into();
    file["modId"] = 789.into();
    file["fileName"] = "Example.jar".into();
    let api = RangeServer::new(vec![api_answer(dependency), api_answer(serde_json::json!([file]))]);
    let error = run_api(&api, prepare_install(
        &state, &client, "fixture-key", &project, &example(), None, "1.21.1",
        Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod",
    )).err().unwrap();
    assert_eq!(expected(error).code, "resource.dependencyConflict");
    assert_eq!(api.count(), 2);
}

#[test]
fn disabled_curseforge_update_must_keep_the_original_bundle_ids() {
    use std::io::Write;
    let (folder, state) = u27_state();
    let directory = folder.path().join("mods");
    fs::create_dir(&directory).unwrap();
    let bundle = directory.join("bundle.jar.disabled");
    let mut zip = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
    zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"[[mods]]\nmodId='alpha'\n[[mods]]\nmodId='beta'\n").unwrap();
    drop(zip.finish().unwrap());
    let current = LocalFile {
        name: "bundle.jar.disabled".into(), enabled: false, fingerprint: 0,
        sha1: file_hashes(&bundle).unwrap().0, size: fs::metadata(&bundle).unwrap().len(),
    };
    let bytes = c9_jar("gamma", "2");
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"new\"")]);
    let port = cdn.address.parse::<std::net::SocketAddr>().unwrap().port();
    let mut file = example();
    file.download_url = Some(format!("http://mediafilez.forgecdn.net:{port}/example.jar"));
    file.file_length = bytes.len() as u64;
    file.hashes[0].value = format!("{:x}", Sha1::digest(&bytes));
    file.hashes[1].value = format!("{:x}", md5::compute(&bytes));
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let result = run_api(&cdn, replace_with_file(
        &Arc::new(state), &directory, ResourceKind::Mod, &project, &file, &current, false,
    ));
    assert_eq!(cdn.count(), 1);
    let error = expected(result.err().expect("disabled bundle lost both IDs"));
    assert_eq!(error.code, "resource.bundleReplacementMissing", "{error:?}");
    assert_eq!(error.params["file"], "bundle.jar.disabled");
    assert_eq!(error.params["ids"], "alpha, beta");
    assert_eq!(file_hashes(&bundle).unwrap().0, current.sha1);
}

#[test]
fn c34_curseforge_update_cannot_drop_an_id_from_the_parked_jar() {
    use std::io::Write;
    let (folder, state) = u27_state();
    let directory = folder.path().join("mods");
    fs::create_dir(&directory).unwrap();
    let bundle = directory.join("bundle.jar");
    let mut zip = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
    zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"[[mods]]\nmodId='first'\n[[mods]]\nmodId='shared'\n").unwrap();
    drop(zip.finish().unwrap());
    let current = LocalFile {
        name: "bundle.jar".into(), enabled: true, fingerprint: 0,
        sha1: file_hashes(&bundle).unwrap().0, size: fs::metadata(&bundle).unwrap().len(),
    };
    let mut file = example();
    let bytes = c9_jar("shared", "2");
    file.file_length = bytes.len() as u64;
    file.hashes[0].value = format!("{:x}", Sha1::digest(&bytes));
    file.hashes[1].value = format!("{:x}", md5::compute(&bytes));
    fs::write(directory.join(&file.file_name), bytes).unwrap();
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let result = tauri::async_runtime::block_on(replace_with_file(
        &Arc::new(state), &directory, ResourceKind::Mod, &project, &file, &current, true,
    ));
    assert!(result.err().is_some_and(|error| error.contains("first")));
    assert!(bundle.is_file());
}

#[test]
fn follow_c34_secondary_descriptor_conflicts_even_if_fabric_is_displayed() {
    use std::io::Write;
    let folder = c9_folder();
    let bundle = folder.path().join("bundle.jar");
    let mut zip = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(br#"{"id":"alpha","name":"Fabric title"}"#).unwrap();
    zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"[[mods]]\nmodId='alpha'\n[[mods]]\nmodId='beta'\n").unwrap();
    drop(zip.finish().unwrap());
    let part = folder.path().join("download.part");
    fs::write(&part, c9_jar("beta", "2")).unwrap();
    let error = refuse_duplicate_mod(&part, folder.path(), &folder.path().join("beta.jar")).unwrap_err();
    assert!(error.contains("beta") && error.contains("bundle.jar"));
    assert!(crate::mod_metadata::declared_mod_ids(&bundle).contains("beta"));
    let display = crate::mod_metadata::cached_metadata(&bundle, &fs::metadata(&bundle).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(display).unwrap()["name"], "Fabric title");
}

#[test]
fn c34_secondary_ids_block_partial_bundle_replacement_in_either_direction() {
    use std::io::Write;
    for (file, metadata) in [
        ("META-INF/mods.toml", "[[mods]]\nmodId='first'\n[[mods]]\nmodId='shared'\n"),
        ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId='first'\n[[mods]]\nmodId='shared'\n"),
        ("mcmod.info", r#"[{"modid":"first"},{"modid":"shared"}]"#),
    ] {
        let folder = c9_folder();
        let next = folder.path().join("next");
        let aside = folder.path().join("aside");
        fs::create_dir(&next).unwrap();
        fs::create_dir(&aside).unwrap();
        let bundle = next.join("bundle.jar");
        let part = next.join("download.part");
        let mut zip = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
        zip.start_file(file, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(metadata.as_bytes()).unwrap();
        drop(zip.finish().unwrap());
        fs::write(&part, c9_jar("shared", "2")).unwrap();
        let target = next.join("new.jar");
        let error = refuse_duplicate_mod(&part, &next, &target).unwrap_err();
        assert!(error.contains("shared") && error.contains("bundle.jar"));
        let error = expected(set_aside_duplicate_mods(&part, &next, "new.jar", &aside, None).unwrap_err());
        assert_eq!(error.code, "resource.bundleReplacementMissing");
        assert_eq!(error.params["file"], "bundle.jar");
        assert_eq!(error.params["ids"], "first");
        assert!(bundle.exists() && !aside.join("bundle.jar").exists());
        fs::rename(&part, next.join("single.jar")).unwrap();
        fs::rename(&bundle, &part).unwrap();
        assert!(refuse_duplicate_mod(&part, &next, &target).is_err());
        set_aside_duplicate_mods(&part, &next, "new.jar", &aside, None).unwrap();
        assert!(aside.join("single.jar").is_file());
    }
}

#[test]
fn planned_mod_is_never_parked_as_a_duplicate() {
    let folder = c9_folder();
    let next = folder.path().join("next");
    let aside = folder.path().join("aside");
    fs::create_dir(&next).unwrap();
    fs::create_dir(&aside).unwrap();
    let root = next.join("Root.jar");
    let part = next.join("download.part");
    fs::write(&root, c9_jar("shared", "1")).unwrap();
    fs::write(&part, c9_jar("shared", "2")).unwrap();
    let planned = HashSet::from(["root.jar".into(), "dependency.jar".into()]);
    let error = set_aside_duplicate_mods(&part, &next, "dependency.jar", &aside, Some(&planned)).unwrap_err();
    assert_eq!(expected(error).code, "resource.dependencyConflict");
    assert!(root.is_file());
    assert!(!aside.join("Root.jar").exists());
}

#[test]
fn staged_curseforge_files_must_match_the_plan_before_commit() {
    let (folder, state) = u27_state();
    let state = Arc::new(state);
    let client = api_client(&state).unwrap();
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let directory = folder.path().join("mods");
    tauri::async_runtime::block_on(async {
        for mismatch in ["sha1", "md5", "size", "missing"] {
            let mut file = example();
            file.dependencies.clear();
            match mismatch {
                "sha1" => file.hashes[0].value = "0".repeat(40),
                "md5" => file.hashes[1].value = "0".repeat(32),
                "size" => file.file_length += 1,
                _ => {}
            }
            let plan = prepare_install(
                &state, &client, "fixture-key", &project, &file, None, "1.21.1",
                Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod",
            ).await.unwrap();
            let result = resource_transactions::install_entries(
                &state, &directory, "Fixture", InstallSource::Curseforge,
                plan.root_destination, plan.projects, plan.entries, ResourceKind::Mod, None, None,
                |(_, file), next, _| async move {
                    let path = next.join(file.file_name);
                    if mismatch != "missing" {
                        fs::write(&path, b"abc").unwrap();
                    }
                    Ok(StagedFile { path, written: true })
                },
            ).await;
            assert!(result.is_err(), "{mismatch}");
            assert!(!directory.exists());
        }
    });
}

#[test]
fn selected_project_and_file_404s_are_discover_errors() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    for script in [
        vec![Scripted::status(404)],
        vec![api_answer(u27_project(Some(true), None)), Scripted::status(404)],
    ] {
        let api = RangeServer::new(script);
        let error = run_api(&api, get_pinned_file_for_plan(
            &client, "fixture-key", "456", "mod", 123, ResourceKind::Mod,
        )).err().unwrap();
        assert_eq!(error.code, "discover.projectNotFound");
    }
}

#[test]
fn shader_update_rejects_an_enabled_mod_even_without_class_or_matching_game_tags() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mods = folder.path().join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join("conflict.jar"), b"abc").unwrap();
    let mut shader = example();
    shader.file_name = "shader.zip".into();
    shader.dependencies = vec![Dependency { mod_id: 999, relation_type: 5 }];
    let mut project = u27_project(Some(true), None);
    project["id"] = 999.into();
    project["classId"] = serde_json::Value::Null;
    let mut installed = u27_file(Some(U27_CDN));
    installed["modId"] = 999.into();
    installed["gameVersions"] = serde_json::json!(["1.19.4", "Forge"]);
    installed["fileFingerprint"] = fingerprint::fingerprint_bytes(b"abc").into();
    let api = RangeServer::new(vec![
        api_answer(project),
        api_answer(serde_json::json!({"exactMatches": [{"id": 999, "file": installed}]})),
    ]);
    let error = expected(run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &shader, folder.path(), "1.21.1", Some("fabric"), None,
    )).unwrap_err());
    assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
    assert_eq!(api.header(1, ":path").as_deref(), Some("/fingerprints/432"));
}

fn assert_shader_hash_conflict(name: &str, md5_only: bool, class: Option<u64>, tags: [&str; 2]) {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mods = folder.path().join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join(name), b"abc").unwrap();
    let mut shader = example();
    shader.file_name = "shader.zip".into();
    shader.dependencies = vec![Dependency { mod_id: 999, relation_type: 5 }];
    let mut project = u27_project(Some(true), None);
    project["id"] = 999.into();
    project["classId"] = serde_json::json!(class);
    let mut installed = u27_file(Some(U27_CDN));
    installed["modId"] = 999.into();
    installed["gameVersions"] = serde_json::json!(tags);
    installed["fileFingerprint"] = fingerprint::fingerprint_bytes(b"abc").into();
    let mut answers = vec![api_answer(project)];
    if md5_only {
        installed["hashes"].as_array_mut().unwrap().remove(0);
        answers.push(api_answer(serde_json::json!({"exactMatches": [{"id": 999, "file": installed}]})));
    }
    answers.push(api_answer(serde_json::json!([installed])));
    let api = RangeServer::new(answers);
    let error = expected(run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &shader, folder.path(), "1.21.1", Some("fabric"), None,
    )).unwrap_err());
    assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
    assert_eq!(api.count(), if md5_only { 3 } else { 2 });
    let query = api.header(api.count() - 1, ":path").unwrap();
    assert!(query.starts_with("/mods/999/files?"), "{query}");
    assert!(!query.contains("gameVersion=") && !query.contains("modLoaderType="), "{query}");
}

#[test]
fn shader_update_rejects_conflicting_mod_with_long_local_name() {
    assert_shader_hash_conflict(&format!("{}.jar", "模".repeat(53)), false, Some(6), ["1.21.1", "Fabric"]);
}

#[test]
fn shader_update_rejects_conflicting_md5_only_mod() {
    assert_shader_hash_conflict("conflict.jar", true, Some(6), ["1.21.1", "Fabric"]);
}

#[test]
fn shader_update_checks_unclassified_conflicts_after_a_fingerprint_miss() {
    assert_shader_hash_conflict("conflict.jar", true, None, ["1.21.1", "Fabric"]);
}

#[test]
fn shader_update_checks_other_game_tags_after_a_fingerprint_miss() {
    assert_shader_hash_conflict(&format!("{}.jar", "模".repeat(53)), false, Some(6), ["1.19.4", "Forge"]);
}

#[test]
fn shader_update_stops_after_a_complete_conflict_listing() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mods = folder.path().join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join("unidentified.jar"), b"unrelated").unwrap();
    let mut shader = example();
    shader.dependencies = vec![Dependency { mod_id: 456, relation_type: 5 }];
    let mut project = u27_project(Some(true), None);
    project["classId"] = serde_json::Value::Null;
    let page = serde_json::json!({
        "data": vec![u27_file(Some(U27_CDN)); 50],
        "pagination": {"totalCount": 50}
    });
    let api = RangeServer::new(vec![
        api_answer(project), api_answer(serde_json::json!({"exactMatches": []})),
        Scripted::ok(page.to_string().as_bytes(), "\"j\""), Scripted::status(403),
    ]);
    let result = run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &shader, folder.path(), "1.21.1", Some("fabric"), None,
    ));
    assert_eq!(api.count(), 3, "one complete page, without an extra lookup");
    result.unwrap();
}

#[test]
fn update_dependency_reports_the_manual_file_and_folder() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mut dependency = u27_project(Some(true), Some(U27_PAGE));
    dependency["id"] = 789.into();
    let mut file = u27_file(None);
    file["modId"] = 789.into();
    let api = RangeServer::new(vec![api_answer(dependency), api_answer(serde_json::json!([file]))]);
    let error = expected(run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &example(), folder.path(), "1.21.1", Some("fabric"), None,
    )).unwrap_err());
    assert_eq!(error.code, "resource.dependencyManualDownload");
    assert_eq!(error.params["name"], "Fixture");
    assert_eq!(error.params["file"], "fixture-1.0.jar");
    assert_eq!(error.params["folder"], "mods");
    assert_eq!(error.params["url"], U27_PAGE);
}

#[test]
fn update_dependency_scan_stops_when_cancelled() {
    let (folder, state) = u27_state();
    let mods = folder.path().join("mods");
    fs::create_dir_all(&mods).unwrap();
    // Hashing these takes seconds in a test build; a cancel ends it within a read.
    for index in 0..4 {
        let file = fs::File::create(mods.join(format!("large-{index}.jar"))).unwrap();
        file.set_len(64 << 20).unwrap();
    }
    let client = api_client(&state).unwrap();
    let task = state.control.begin("resource-update", "large-0.jar", "更新资源及必需前置").unwrap();
    let api = RangeServer::new(Vec::new());
    let (result, cancelled) = run_api(&api, async {
        let selected = example();
        let check = check_dependencies(
            &state, &client, "fixture-key", &selected, folder.path(), "1.21.1", Some("fabric"), None,
        );
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            state.control.cancel(&task);
            Instant::now()
        };
        futures_util::future::join(check, cancel).await
    });
    let elapsed = cancelled.elapsed();
    assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
    assert!(elapsed < Duration::from_secs(1), "the cancel waited {elapsed:?}");
    assert_eq!(api.count(), 0);
    state.control.finish(&task, Some(crate::downloads::CANCELLED));
}

#[test]
fn update_fingerprint_scan_stops_inside_a_file_when_cancelled() {
    let (folder, state) = u27_state();
    let name = "large.zip";
    fs::File::create(folder.path().join(name)).unwrap().set_len(64 << 20).unwrap();
    let task = state.control.begin("resource-update", name, "更新资源及必需前置").unwrap();
    let api = RangeServer::new(Vec::new());
    let (result, cancelled) = run_api(&api, async {
        let scan = local_files(&state, folder.path(), vec![(name.into(), true)]);
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            state.control.cancel(&task);
            Instant::now()
        };
        futures_util::future::join(scan, cancel).await
    });
    let elapsed = cancelled.elapsed();
    state.control.finish(&task, Some(crate::downloads::CANCELLED));
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(elapsed < Duration::from_secs(1), "the cancel waited {elapsed:?}");
}

#[test]
fn update_dependency_reports_a_missing_incompatible_project() {
    let (folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mut selected = example();
    selected.dependencies[0].relation_type = 5;
    let api = RangeServer::new(vec![Scripted::status(404)]);
    let error = expected(run_api(&api, check_dependencies(
        &state, &client, "fixture-key", &selected, folder.path(), "1.21.1", Some("fabric"), None,
    )).unwrap_err());
    assert_eq!(error.code, "resource.dependencyUnavailable");
    assert_eq!(error.params["name"], "789");
}

#[test]
fn optifine_mod_browsing_keeps_the_game_but_omits_the_loader() {
    let (folder, state) = u27_state();
    let directory = folder.path().join("game/versions/optifine-test");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("optifine-test.json"),
        r#"{"inheritsFrom":"1.21.1","launcherMetadata":{"loader":"optifine"}}"#).unwrap();
    let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
    crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
    let source = tauri::async_runtime::block_on(curseforge_source(
        &state, "456", Some("optifine-test"), None, "mod",
    )).unwrap();
    assert_eq!(source.game, "1.21.1");
    assert_eq!(source.loader, None);
    let mut versions = vec![curseforge_version(&example(), "1.21.1")];
    versions[0].loaders = vec!["optifine".into()];
    apply_loader_compatibility(&mut versions, source.target.as_ref(), "mod");
    assert!(!versions[0].compatible);
    let (_, query) = curseforge_search_query(
        String::new(), "mod", Some(source.game), Some("optifine".into()), None, None, None,
    ).unwrap();
    assert_eq!(query.param("modLoaderType"), None);
    assert_eq!(query.param("gameVersion"), Some("1.21.1"));
}

#[test]
fn missing_required_project_or_file_list_names_the_dependency() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let project = serde_json::from_value(u27_project(Some(true), None)).unwrap();
    let mut dependency = u27_project(Some(true), None);
    dependency["id"] = 789.into();
    for script in [
        vec![Scripted::status(404)],
        vec![api_answer(dependency), Scripted::status(404)],
    ] {
        let api = RangeServer::new(script);
        let error = run_api(&api, prepare_install(
            &state, &client, "fixture-key", &project, &example(), None, "1.21.1",
            Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod",
        )).err().unwrap();
        let error = expected(error);
        assert_eq!(error.code, "resource.dependencyUnavailable");
        assert_eq!(error.params["name"], "789");
    }
}

#[test]
fn unpinned_install_walks_past_server_packs_and_compares_instants_then_ids() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mut server = u27_file(Some(U27_CDN));
    server["isServerPack"] = true.into();
    let file = |id: u64, date: &str| {
        let mut file = u27_file(Some(U27_CDN));
        file["id"] = id.into();
        file["fileDate"] = date.into();
        file
    };
    let api = RangeServer::new(vec![
        api_answer(vec![server; 50].into()),
        api_answer(serde_json::json!([
            file(101, "2026-01-01T00:00:00Z"),
            file(102, "2026-01-01T00:00:00.500Z"),
            file(103, "2026-01-01T00:00:00.5Z"),
        ])),
    ]);
    let selected = run_api(&api, newest_release(
        &state, &client, "fixture-key", 456, "1.21.1", Some("fabric"), None,
    )).unwrap().unwrap();
    assert_eq!(selected.id, 103);
    assert!(api.header(1, ":path").unwrap().contains("index=50"));
}

#[test]
fn update_reports_an_incomplete_scan_at_the_page_limit() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mut beta = u27_file(Some(U27_CDN));
    beta["releaseType"] = 2.into();
    beta["id"] = 124.into();
    let api = RangeServer::repeating(vec![api_answer(vec![beta; 50].into())]);
    let result = run_api(&api, newest_release(
        &state, &client, "fixture-key", 456, "1.21.1", Some("fabric"), Some(&example()),
    ));
    assert_eq!(api.count(), 10);
    assert_eq!(result.err().as_deref(), Some(crate::errors::resources::VERSION_PAGE_LIMIT));
}

#[test]
fn unpinned_install_reports_an_incomplete_scan_at_the_page_limit() {
    let (_folder, state) = u27_state();
    let client = api_client(&state).unwrap();
    let mut unavailable = u27_file(Some(U27_CDN));
    unavailable["isAvailable"] = false.into();
    let api = RangeServer::repeating(vec![api_answer(vec![unavailable; 50].into())]);
    let error = run_api(&api, newest_release(
        &state, &client, "fixture-key", 456, "1.21.1", Some("fabric"), None,
    )).err().unwrap();
    assert_eq!(error, crate::errors::resources::VERSION_PAGE_LIMIT);
    assert_eq!(api.count(), 10);
}

#[test]
fn manifest_and_project_batches_split_404s_down_to_individual_ids() {
    let (_folder, state) = u27_state();
    let session = CfSession { client: api_client(&state).unwrap(), key: "fixture-key".into() };
    let mut last = u27_file(Some(U27_CDN));
    last["id"] = 125.into();
    last["modId"] = 789.into();
    let api = RangeServer::new(vec![
        Scripted::status(404),
        api_answer(serde_json::json!([u27_file(Some(U27_CDN))])),
        Scripted::status(404),
        Scripted::status(404),
        api_answer(serde_json::json!([last])),
        Scripted::status(404),
        api_answer(serde_json::json!([u27_project(Some(true), None)])),
        Scripted::status(404),
    ]);
    let (files, projects) = run_api(&api, manifest_files(&state, &session, &[125, 123, 124, 125])).unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.contains_key(&123) && files.contains_key(&125));
    assert_eq!(projects.len(), 1);
    assert!(projects.contains_key(&456));
    assert_eq!(api.count(), 8);
}

fn c9_folder() -> crate::staging::StagingDirectory {
    crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cf-duplicate-tests").join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap()
}

/// A jar of more than 1 MiB declaring `mod_id`.
fn c9_jar(mod_id: &str, version: &str) -> Vec<u8> {
    use std::io::Write;
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", stored).unwrap();
    zip.write_all(format!(r#"{{"id":"{mod_id}","version":"{version}"}}"#).as_bytes()).unwrap();
    zip.start_file("data.bin", stored).unwrap();
    zip.write_all(&(0..1_200_000).map(|index| (index * 29 % 251) as u8).collect::<Vec<_>>()).unwrap();
    zip.finish().unwrap().into_inner()
}

fn c9_key(bytes: &[u8]) -> crate::part_store::PartKey {
    crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &format!("{:x}", Sha1::digest(bytes)), bytes.len() as u64).unwrap()
}

#[test]
fn c9_a_disabled_update_keeps_its_verified_download_listed() {
    let folder = c9_folder();
    let next = folder.path().join("next");
    fs::create_dir(&next).unwrap();
    let bytes = c9_jar("example", "new");
    let store = crate::part_store::PartStore::new(folder.path().join("parts"));
    for taken in [false, true] {
        let reuse = crate::part_store::Reuse::new(store.clone());
        let downloaded = next.join("new.jar");
        fs::write(&downloaded, &bytes).unwrap();
        reuse.add(&c9_key(&bytes), bytes.len() as u64, &downloaded);
        if taken {
            fs::write(next.join("new.jar.disabled"), b"another file").unwrap();
            assert!(publish_disabled(&downloaded, &next, "new.jar", Some(&reuse)).is_err());
            assert_eq!(fs::read(next.join("new.jar.disabled")).unwrap(), b"another file");
        } else {
            assert_eq!(publish_disabled(&downloaded, &next, "new.jar", Some(&reuse)).unwrap(), next.join("new.jar.disabled"));
        }
        // Wherever the file is now, a stage that is thrown away hands it back.
        reuse.restore();
        assert!(!downloaded.exists() && (taken || !next.join("new.jar.disabled").exists()), "taken={taken}");
        let part = store.open(&c9_key(&bytes), bytes.len() as u64).unwrap().unwrap();
        assert!(part.complete(), "taken={taken}");
        part.discard();
        let _ = fs::remove_file(next.join("new.jar.disabled"));
    }
}

#[test]
fn c9_a_download_refused_after_its_part_hands_the_verified_file_back() {
    let folder = c9_folder();
    let state = LauncherState::test_fixture(folder.path().join("data"), crate::models::Persisted::default(), crate::storage::test_client());
    state
        .update(|persisted| {
            persisted.config.proxy_mode = "none".into();
            Ok(())
        })
        .unwrap();
    let bytes = c9_jar("example", "new");
    let cdn = crate::parts::range_server::RangeServer::new(vec![crate::parts::range_server::Scripted::ok(&bytes, "\"r\"")]);
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| {
        *endpoints.borrow_mut() = Some(crate::modrinth_api::TestEndpoints {
            modrinth_api: String::new(),
            curseforge_api: String::new(),
            cdn: cdn.address.parse().unwrap(),
            prepared_version: None,
        })
    });
    let port = cdn.address.rsplit(':').next().unwrap();
    let file: CfFile = serde_json::from_value(serde_json::json!({
        "id": 20001, "modId": 456, "gameId": 432, "isAvailable": true, "fileName": "new.jar",
        "fileLength": bytes.len(), "downloadUrl": format!("http://edge.forgecdn.net:{port}/files/new.jar"),
        "hashes": [{"algo": 1, "value": format!("{:x}", Sha1::digest(&bytes))}, {"algo": 2, "value": format!("{:x}", md5::compute(&bytes))}],
        "gameVersions": ["1.21.1", "Fabric"], "dependencies": [], "fileDate": "2026-01-02T00:00:00Z"
    }))
    .unwrap();
    let project: Project = serde_json::from_value(serde_json::json!({
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    }))
    .unwrap();
    // A new instance already holding an enabled copy of the mod: the
    // download is refused after its part was checked.
    let mods = folder.path().join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join("other.jar"), c9_jar("example", "other")).unwrap();
    let store = crate::part_store::PartStore::new(folder.path().join("parts"));
    let reuse = crate::part_store::Reuse::new(store.clone());
    let result = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(download(
        &state,
        &project,
        &file,
        &mods,
        ResourceKind::Mod,
        Duplicates::Refuse,
        Some(&reuse),
        None,
    ));
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    let Err(error) = result else { panic!("the duplicate must be refused") };
    assert!(error.contains("other.jar"), "{error}");
    let names: Vec<_> = fs::read_dir(&mods).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !crate::parts::scanner_copy(name)).collect();
    assert_eq!(names, ["other.jar"], "nothing is left in the folder");
    assert_eq!(cdn.count(), 1);
    let part = store.open(&c9_key(&bytes), bytes.len() as u64).unwrap().unwrap();
    assert!(part.complete(), "the verified bytes went back to their part");
}

#[test]
fn c6_a_second_enabled_copy_of_the_same_mod_is_refused() {
    use std::io::Write;
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cf-duplicate-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let jar = |path: &Path, id: &str| {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(format!(r#"{{"id":"{id}","version":"1"}}"#).as_bytes()).unwrap();
        zip.finish().unwrap();
    };
    let mods = fixture.path().join("mods");
    fs::create_dir(&mods).unwrap();
    jar(&mods.join("example-2.jar"), "example");
    let downloaded = mods.join(".curseforge-fixture.part");
    jar(&downloaded, "example");
    let target = mods.join("example-1.jar");
    let error = refuse_duplicate_mod(&downloaded, &mods, &target).unwrap_err();
    assert!(error.contains("example-2.jar") && error.contains("example"), "{error}");
    assert!(mods.join("example-2.jar").exists(), "the existing file stays");

    jar(&downloaded, "other");
    assert!(refuse_duplicate_mod(&downloaded, &mods, &target).is_ok());
    fs::rename(mods.join("example-2.jar"), mods.join("example-2.jar.disabled")).unwrap();
    jar(&downloaded, "example");
    assert!(refuse_duplicate_mod(&downloaded, &mods, &target).is_ok(), "a disabled copy is not a duplicate");
    fs::write(&downloaded, b"not a jar").unwrap();
    assert!(refuse_duplicate_mod(&downloaded, &mods, &target).is_ok(), "unknown mod IDs keep the old behaviour");
}

#[test]
fn c6_cf_publish_never_replaces_a_file_that_appeared() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/cf-duplicate-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let source = fixture.path().join("new.part");
    let target = fixture.path().join("example.jar");
    fs::write(&source, b"verified").unwrap();
    fs::write(&target, b"user bytes").unwrap();
    assert!(crate::storage::publish_archive_file(&source, &target).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"user bytes");
}

fn example() -> CfFile {
    serde_json::from_value(serde_json::json!({
        "id":123,"modId":456,"gameId":432,"isAvailable":true,
        "fileName":"example.jar","fileLength":3,"downloadUrl":"https://mediafilez.forgecdn.net/files/example.jar",
        "hashes":[{"algo":1,"value":"a9993e364706816aba3e25717850c26c9cd0d89d"},{"algo":2,"value":"900150983cd24fb0d6963f7d28e17f72"}],
        "gameVersions":["1.21.1","Fabric"],"dependencies":[{"modId":789,"relationType":3}]
    })).unwrap()
}

fn u27_project(allow: Option<bool>, website: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "id":456,"gameId":432,"name":"Fixture","slug":"fixture","summary":"Fixture",
        "classId":6,"downloadCount":0.0,"authors":[],"allowModDistribution":allow,
        "links":{"websiteUrl":website}
    })
}

fn u27_file(url: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "id":123,"modId":456,"gameId":432,"isAvailable":true,
        "fileName":"fixture-1.0.jar","displayName":"Fixture 1.0","fileLength":3,"downloadUrl":url,
        "hashes":[{"algo":1,"value":"a9993e364706816aba3e25717850c26c9cd0d89d"},{"algo":2,"value":"900150983cd24fb0d6963f7d28e17f72"}],
        "gameVersions":["1.21.1","Fabric"],"dependencies":[]
    })
}

const U27_CDN: &str = "https://mediafilez.forgecdn.net/files/fixture-1.0.jar";
const U27_PAGE: &str = "https://www.curseforge.com/minecraft/mc-mods/fixture";

/// A launcher whose only game folder is a fixture with a Fabric 1.21.1
/// profile and a vanilla 1.21.1 profile.
fn u27_state() -> (crate::staging::StagingDirectory, LauncherState) {
    let folder = c9_folder();
    let game = folder.path().join("game");
    for (id, metadata) in [
        ("fabric-test", serde_json::json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}],"launcherMetadata":{"loaderVersion":"0.16.9"}})),
        ("1.21.1", serde_json::json!({"id":"1.21.1"})),
    ] {
        let directory = game.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    let state = LauncherState::test_fixture(
        folder.path().join("data"),
        crate::models::Persisted {
            config: crate::models::Config {
                game_directory: game.to_string_lossy().into_owned(),
                proxy_mode: "none".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    (folder, state)
}

/// Plans file 123 of project 456 against a loopback CurseForge API that
/// answers with `project` and then `file`; returns the paths it was asked for.
fn u27_plan(state: &LauncherState, project: serde_json::Value, file: serde_json::Value) -> (AppResult<ResourceTargetPlan>, Vec<String>) {
    use crate::parts::range_server::{RangeServer, Scripted};
    let answer = |data: serde_json::Value| Scripted::ok(serde_json::json!({ "data": data }).to_string().as_bytes(), "\"j\"");
    let api = RangeServer::new(vec![answer(project), answer(file)]);
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| {
        *endpoints.borrow_mut() = Some(crate::modrinth_api::TestEndpoints {
            modrinth_api: String::new(),
            curseforge_api: format!("http://{}", api.address),
            cdn: api.address.parse().unwrap(),
            prepared_version: None,
        })
    });
    let client = api_client(state).unwrap();
    let plan = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(pinned_targets(
        state,
        &client,
        "fixture-key",
        "456",
        "mod",
        123,
        async { Err::<serde_json::Value, String>("offline".into()) },
    ));
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    let paths = (0..api.count()).filter_map(|index| api.header(index, ":path")).collect();
    (plan, paths)
}

#[test]
fn u27_pinned_plan_fetch_plans_a_manual_only_file_that_the_install_still_refuses() {
    let (_folder, state) = u27_state();
    let (plan, paths) = u27_plan(&state, u27_project(Some(true), Some(U27_PAGE)), u27_file(None));
    let plan = plan.unwrap();
    assert_eq!(paths, ["/mods/456", "/mods/456/files/123"]);
    assert!(plan.manual_only);
    let download = plan.manual_download.as_ref().unwrap();
    assert_eq!(download.reason, ManualReason::NoDownloadUrl);
    assert_eq!(download.url, "https://www.curseforge.com/minecraft/mc-mods/fixture/files/123");
    assert_eq!(download.display_name, "Fixture 1.0");
    assert_eq!(download.file_name, "fixture-1.0.jar");
    let fabric = plan.targets.iter().find(|row| row.version_id == "fabric-test").unwrap();
    assert!(fabric.compatible, "the targets are still planned for the file");
    // The install keeps refusing the same file, with a stable code that
    // names it so the picker can be shown for it.
    let project: Project = serde_json::from_value(u27_project(Some(true), Some(U27_PAGE))).unwrap();
    let file: CfFile = serde_json::from_value(u27_file(None)).unwrap();
    let refusal = crate::errors::expected(validate_pinned_file(&project, &file, 123, ResourceKind::Mod).unwrap_err());
    assert_eq!(refusal.code, "resource.manualDownload");
    assert_eq!(refusal.params["fileId"], "123");

    for (allow, url, reason) in [
        (Some(false), Some(U27_CDN), ManualReason::DistributionForbidden),
        (None, Some("https://downloads.example.test/fixture-1.0.jar"), ManualReason::UntrustedUrl),
    ] {
        let (plan, _) = u27_plan(&state, u27_project(allow, Some(U27_PAGE)), u27_file(url));
        let plan = plan.unwrap();
        assert!(plan.manual_only, "{reason:?}");
        assert_eq!(plan.manual_download.unwrap().reason, reason);
        // The install without a chosen file refuses the same files with the
        // code that opens the manual section, never a generic error.
        let project: Project = serde_json::from_value(u27_project(allow, Some(U27_PAGE))).unwrap();
        let file: CfFile = serde_json::from_value(u27_file(url)).unwrap();
        let refusal = crate::errors::expected(manual_install_refusal(&project, &file).expect("refused"));
        assert_eq!(refusal.code, "resource.manualDownload", "{reason:?}");
    }
    let project: Project = serde_json::from_value(u27_project(Some(true), Some(U27_PAGE))).unwrap();
    let file: CfFile = serde_json::from_value(u27_file(Some(U27_CDN))).unwrap();
    assert!(manual_install_refusal(&project, &file).is_none(), "a downloadable file installs");

    let (plan, _) = u27_plan(&state, u27_project(Some(true), Some(U27_PAGE)), u27_file(Some(U27_CDN)));
    let plan = plan.unwrap();
    assert!(!plan.manual_only && plan.manual_download.is_none(), "a downloadable file is planned as before");

    // Planning still refuses what the install would refuse for other reasons.
    let mut bad_hash = u27_file(Some(U27_CDN));
    bad_hash["hashes"] = serde_json::json!([{"algo":1,"value":"not-a-sha1"}]);
    let (plan, _) = u27_plan(&state, u27_project(Some(true), Some(U27_PAGE)), bad_hash);
    assert!(plan.unwrap_err().detail.unwrap_or_default().contains("校验值"));
    let mut wrong_type = u27_file(None);
    wrong_type["fileName"] = "fixture-1.0.zip".into();
    let (plan, _) = u27_plan(&state, u27_project(Some(true), Some(U27_PAGE)), wrong_type);
    assert!(plan.unwrap_err().detail.unwrap_or_default().contains("文件类型"), "a manual-only file is still checked");
}

#[test]
fn u27_manual_reasons_follow_the_install_checks() {
    let check = |allow: Option<bool>, url: Option<&str>| {
        let project: Project = serde_json::from_value(u27_project(allow, None)).unwrap();
        let file: CfFile = serde_json::from_value(u27_file(url)).unwrap();
        manual_reason(&project, &file)
    };
    assert_eq!(check(Some(false), Some(U27_CDN)), Some(ManualReason::DistributionForbidden));
    assert_eq!(check(Some(false), None), Some(ManualReason::DistributionForbidden));
    assert_eq!(check(Some(true), None), Some(ManualReason::NoDownloadUrl));
    assert_eq!(check(None, Some("")), Some(ManualReason::NoDownloadUrl));
    assert_eq!(check(None, Some("http://mediafilez.forgecdn.net/files/fixture-1.0.jar")), Some(ManualReason::UntrustedUrl));
    assert_eq!(check(None, Some("https://forgecdn.net.example.test/fixture-1.0.jar")), Some(ManualReason::UntrustedUrl));
    assert_eq!(check(Some(true), Some(U27_CDN)), None);
    assert_eq!(check(None, Some(U27_CDN)), None);
}

#[test]
fn u27_manual_file_links_name_the_file_and_stay_inside_the_opener_scope() {
    let capabilities: serde_json::Value = serde_json::from_str(include_str!("../../capabilities/default.json")).unwrap();
    let scope: Vec<String> = capabilities["permissions"].as_array().unwrap().iter()
        .find(|entry| entry["identifier"] == "opener:allow-open-url").unwrap()["allow"]
        .as_array().unwrap().iter().filter_map(|entry| entry["url"].as_str().map(str::to_owned)).collect();
    // The opener's glob patterns let a trailing `*` match `/` as well.
    let allowed = |url: &str| scope.iter().any(|pattern| pattern.strip_suffix('*').map_or(pattern == url, |prefix| url.starts_with(prefix)));
    let file: CfFile = serde_json::from_value(u27_file(None)).unwrap();
    let project_page = "https://www.curseforge.com/projects/456";
    for (website, expected) in [
        (Some(U27_PAGE), "https://www.curseforge.com/minecraft/mc-mods/fixture/files/123"),
        (Some("https://www.curseforge.com/minecraft/shaders/fixture-shader/"), "https://www.curseforge.com/minecraft/shaders/fixture-shader/files/123"),
        (Some("https://www.curseforge.com/minecraft/texture-packs/fixture_pack"), "https://www.curseforge.com/minecraft/texture-packs/fixture_pack/files/123"),
        (None, project_page),
        (Some("not a link"), project_page),
        (Some("http://www.curseforge.com/minecraft/mc-mods/fixture"), project_page),
        (Some("https://curseforge.com/minecraft/mc-mods/fixture"), project_page),
        (Some("https://www.curseforge.com.example.test/minecraft/mc-mods/fixture"), project_page),
        (Some("https://user@www.curseforge.com/minecraft/mc-mods/fixture"), project_page),
        (Some("https://www.curseforge.com:8443/minecraft/mc-mods/fixture"), project_page),
        (Some("https://www.curseforge.com/minecraft/mc-mods/fixture?page=2"), project_page),
        (Some("https://www.curseforge.com/minecraft/mc-mods/fixture#files"), project_page),
        (Some("https://www.curseforge.com/minecraft/mc-mods/fixture/files/999"), project_page),
        (Some("https://www.curseforge.com/minecraft/modpacks/fixture"), project_page),
        (Some("https://www.curseforge.com/minecraft/mc-mods/fix%2Fture"), project_page),
    ] {
        let project: Project = serde_json::from_value(u27_project(Some(false), website)).unwrap();
        let url = file_page(&project, &file);
        assert_eq!(url, expected, "{website:?}");
        assert!(allowed(&url), "{url} is outside the opener scope");
    }
}

#[test]
fn u1264_curseforge_creation_uses_only_exact_eligible_file_metadata() {
    let mut project: Project = serde_json::from_value(serde_json::json!({
        "id":456,"gameId":432,"name":"Fixture","slug":"fixture","summary":"Fixture",
        "classId":6,"downloadCount":0.0,"authors":[],"allowModDistribution":true
    })).unwrap();
    let mut file = example();
    let kind = ResourceKind::Mod;
    validate_pinned_file(&project, &file, 123, kind).unwrap();
    assert!(validate_pinned_file(&project, &file, 124, kind).is_err());
    assert!(validate_pinned_file(&project, &file, 123, ResourceKind::Shader).is_err());
    let metadata = pinned_metadata(&file, kind);
    crate::resource_targets::validate_pinned_creation_pair(&metadata, kind, "fabric", "1.21.1").unwrap();
    assert!(crate::resource_targets::validate_pinned_creation_pair(&metadata, kind, "quilt", "1.21.1").is_err());
    assert!(crate::resource_targets::validate_pinned_creation_pair(&metadata, kind, "fabric", "1.21.2").is_err());
    project.allow_mod_distribution = Some(false);
    assert!(validate_pinned_file(&project, &file, 123, kind).is_err());
    project.allow_mod_distribution = Some(true);
    file.file_name = "../outside.jar".into();
    assert!(validate_pinned_file(&project, &file, 123, kind).is_err());
}

#[test]
fn curseforge_details_without_a_target_keep_available_versions() {
    let project: Project = serde_json::from_value(serde_json::json!({
        "id":456, "gameId":432, "name":"Example", "slug":"example", "classId":6
    }))
    .unwrap();
    let details = curseforge_details(project, vec![example()], "mod", "");
    assert_eq!(details.versions.len(), 1);
    assert!(!details.versions[0].compatible);
    assert_eq!(details.versions[0].loaders, ["fabric"]);
}
#[test]
fn official_file_contract_and_loader_tags_are_checked() {
    let file = example();
    assert!(compatible(&file, "1.21.1", Some("fabric")));
    assert!(!compatible(&file, "1.21.1", Some("forge")));
    assert!(!compatible(&file, "1.20.1", Some("fabric")));
    assert_eq!(file.dependencies[0].relation_type, 3);
    assert_eq!(loader_code("neoforge").unwrap(), 6);
}
#[test]
fn sha1_and_md5_both_must_match_before_commit() {
    let file = example();
    let expected = expected_hashes(&file).unwrap();
    assert!(matches(
        &(
            "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
            "900150983cd24fb0d6963f7d28e17f72".into(),
            3
        ),
        3,
        &expected
    ));
    assert!(!matches(
        &(
            "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
            "00000000000000000000000000000000".into(),
            3
        ),
        3,
        &expected
    ));
}
#[test]
fn cdn_redirects_and_project_ids_reject_external_hosts() {
    assert!(download_url("https://mediafilez.forgecdn.net/files/a.jar").is_ok());
    for url in [
        "http://mediafilez.forgecdn.net/a.jar",
        "https://mediafilez.forgecdn.net.evil.example/a.jar",
        "https://user@edge.forgecdn.net/a.jar",
        "https://edge.forgecdn.net:444/a.jar",
    ] {
        assert!(download_url(url).is_err());
    }
    for id in ["../1", "0", "-1", "4294967296", "1?secret"] {
        assert!(project_id(id).is_err());
    }
}

#[test]
fn curseforge_details_map_official_dependency_relationships() {
    let project = Project {
        id: 42,
        game_id: 432,
        name: "Example".into(),
        slug: "example".into(),
        summary: "Summary".into(),
        class_id: Some(6),
        download_count: 12.0,
        authors: vec![Author {
            name: "Author".into(),
        }],
        logo: None,
        latest_files_indexes: vec![],
        latest_files: vec![],
        allow_mod_distribution: None,
        links: Default::default(),
    };
    let file = CfFile {
        id: 99,
        mod_id: 42,
        game_id: 0,
        is_available: true,
        file_name: "example.jar".into(),
        file_length: 1,
        download_url: None,
        hashes: vec![],
        game_versions: vec!["1.21.1".into()],
        dependencies: vec![
            Dependency {
                mod_id: 1,
                relation_type: 1,
            },
            Dependency {
                mod_id: 2,
                relation_type: 2,
            },
            Dependency {
                mod_id: 3,
                relation_type: 3,
            },
            Dependency {
                mod_id: 4,
                relation_type: 4,
            },
            Dependency {
                mod_id: 5,
                relation_type: 5,
            },
        ],
        file_date: "2026-01-01".into(),
        is_server_pack: false,
        release_type: 1,
        display_name: String::new(),
        file_fingerprint: 0,
    };
    let details = curseforge_details(project, vec![file], "mod", "1.21.1");
    assert!(details.versions.iter().all(|version| version.compatible));
    let kinds: Vec<_> = details
        .dependencies
        .iter()
        .map(|dependency| dependency.kind.as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "embedded",
            "optional",
            "required",
            "unknown",
            "incompatible"
        ]
    );
}

#[test]
fn project_page_only_allows_https_www_curseforge_links() {
    let make = |link: Option<&str>| Project {
        id: 789,
        game_id: 432,
        name: "Dependency".into(),
        slug: "dependency".into(),
        summary: String::new(),
        class_id: Some(6),
        download_count: 0.0,
        authors: vec![],
        logo: None,
        latest_files_indexes: vec![],
        latest_files: vec![],
        allow_mod_distribution: Some(true),
        links: Links {
            website_url: link.map(str::to_owned),
        },
    };
    let fallback = "https://www.curseforge.com/projects/789";
    assert_eq!(
        project_page(&make(Some("https://www.curseforge.com/minecraft/mc-mods/dep"))),
        "https://www.curseforge.com/minecraft/mc-mods/dep"
    );
    for untrusted in [
        None,
        Some("http://www.curseforge.com/minecraft/mc-mods/dep"),
        Some("https://curseforge.com/minecraft/mc-mods/dep"),
        Some("https://www.curseforge.com:8443/minecraft/mc-mods/dep"),
        Some("https://user@www.curseforge.com/minecraft/mc-mods/dep"),
        Some("https://evil.example/minecraft/mc-mods/dep"),
    ] {
        assert_eq!(project_page(&make(untrusted)), fallback, "{untrusted:?}");
    }
}

#[test]
fn restricted_file_rule_and_pinned_plan_with_dependencies() {
    let mut project: Project = serde_json::from_value(serde_json::json!({
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    }))
    .unwrap();
    let mut file = example();
    assert!(!is_restricted_file(&project, &file));
    project.allow_mod_distribution = Some(false);
    assert!(is_restricted_file(&project, &file));
    project.allow_mod_distribution = Some(true);
    file.download_url = None;
    assert!(is_restricted_file(&project, &file));
    file.download_url = Some("https://evil.example/a.jar".into());
    assert!(is_restricted_file(&project, &file));
    file.download_url = Some("https://mediafilez.forgecdn.net/files/example.jar".into());
    assert!(!is_restricted_file(&project, &file));

    // A pinned CurseForge file that declares required dependencies still
    // offers new-instance creation (never gated by the removed can_create_pinned).
    assert_eq!(file.dependencies[0].relation_type, 3);
    let deps = pinned_metadata(&file, ResourceKind::Mod).dependencies;
    assert_eq!(deps[0].kind, "required");
    assert_eq!(deps[0].project_id, file.dependencies[0].mod_id.to_string());
    let manifest = vec![("1.21.1".into(), "release".into())];
    let plan = pinned_target_plan(
        "456",
        "mod",
        ResourceKind::Mod,
        &project,
        &file,
        &[],
        &manifest,
    );
    assert!(plan.suggestion.is_some(), "{plan:?}");
    assert!(plan.unsupported_reason.is_none(), "{plan:?}");
    assert!(!plan.manual_only && plan.manual_download.is_none(), "{plan:?}");

    // A restricted pinned root file that also declares required dependencies
    // still produces d13's manual-only plan with its details and targets.
    let (_folder, state) = u27_state();
    let mut restricted_with_deps = u27_file(None);
    restricted_with_deps["dependencies"] = serde_json::json!([{"modId": 789, "relationType": 3}]);
    let (manual_plan, _) = u27_plan(
        &state,
        u27_project(Some(false), Some(U27_PAGE)),
        restricted_with_deps,
    );
    let manual_plan = manual_plan.unwrap();
    assert!(manual_plan.manual_only, "{manual_plan:?}");
    assert!(manual_plan.unsupported_reason.is_none(), "{manual_plan:?}");
    let download = manual_plan.manual_download.as_ref().unwrap();
    assert_eq!(download.reason, ManualReason::DistributionForbidden);
    assert_eq!(download.url, "https://www.curseforge.com/minecraft/mc-mods/fixture/files/123");
    assert_eq!(download.file_name, "fixture-1.0.jar");
    assert!(
        manual_plan.targets.iter().any(|row| row.version_id == "fabric-test" && row.compatible),
        "compatible targets stay planned for the manual-only folder hint"
    );
}

#[test]
fn installed_dependencies_grouping_is_deterministic_and_prefers_resolved_file_id() {
    let mut a = example();
    a.id = 100;
    a.file_name = "a-old.jar".into();
    let mut b = example();
    b.id = 200;
    b.file_name = "z-selected.jar".into();
    let mut c = example();
    c.id = 150;
    c.file_name = "m-mid.jar".into();

    // Without preference: sorted alphabetically by filename.
    let mut identified = HashMap::new();
    identified.insert("z-selected.jar".into(), (456, b.clone()));
    identified.insert("a-old.jar".into(), (456, a.clone()));
    identified.insert("m-mid.jar".into(), (456, c.clone()));
    let plain = group_installed(identified.clone(), None);
    let names: Vec<_> = plain[&456].iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["a-old.jar", "m-mid.jar", "z-selected.jar"]);

    // Preferring file id 200 puts z-selected.jar first, then remaining sorted.
    let preferred = group_installed(identified, Some((456, 200)));
    let names: Vec<_> = preferred[&456].iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["z-selected.jar", "a-old.jar", "m-mid.jar"]);
}

#[test]
fn curseforge_search_extracts_sorted_unique_loaders_from_indexes_and_files() {
    let indexes = vec![
        FileIndex {
            game_version: "1.21.1".into(),
            mod_loader: Some(4),
        },
        FileIndex {
            game_version: "1.21.1".into(),
            mod_loader: Some(6),
        },
        FileIndex {
            game_version: "1.20.1".into(),
            mod_loader: Some(99),
        },
    ];
    let mut file = example();
    file.game_versions = vec!["1.20.1".into(), "Forge".into(), "Fabric".into()];
    assert_eq!(
        extract_cf_search_loaders(&indexes, &[file]),
        vec!["fabric", "forge", "neoforge"]
    );
}
