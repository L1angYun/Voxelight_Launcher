use crate::{
    downloads::CANCELLED, errors::resources::MODRINTH_RATE_LIMITED,
    instance_guards::{require_target_stopped, target_running},
    local_resources::{DeleteResourceGroup, DeleteResourcesResult, delete_local_resources_inner, local_resource, toggle_resource_for_state},
    models::{Instance, Persisted},
    modrinth_api::{Dependency, FileHashes, ResourceFile, TEST_ENDPOINTS, TestEndpoints, cdn_url},
    parts::range_server::{RangeServer, Scripted},
    resource_deletion::{DELETE_COMMITTED, DELETE_INTENT, DELETE_STAGE_PREFIX, DeleteEntry, DeleteIntent, delete_batch_using, recover_deletion, require_no_deletions, write_delete_intent},
    resource_recovery::recover_interrupted_resources,
    resource_downloads::{download_verified_progress, refused, resource_parts},
    resource_projects::modrinth_details, resource_targets::PREPARED_INSTALL,
    resource_tasks::finish_resource_task, resource_transactions,
    resource_updates::{CheckOwner, check_resource_updates_for_state, check_target, curseforge_part, recover_resource_update_inner},
    resources::*, storage::validate_id,
    resource_paths::resource_directory,
    version_context::{count_enabled_mods, detect_loader, loader_version, version_context},
};
use sha2::{Digest, Sha512};
use std::{collections::HashSet, fs, io::Read, path::{Path, PathBuf}, time::Duration};

#[test]
fn c5_count_enabled_mods_counts_only_enabled_top_level_jar_files() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/mod-count-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let mods = fixture.path().join("mods");
    assert_eq!(count_enabled_mods(&mods), Ok(0), "a missing folder means no mods");
    fs::create_dir_all(mods.join("sub")).unwrap();
    fs::create_dir(mods.join("e.jar")).unwrap();
    for name in ["a.jar", "B.JAR", "c.jar.disabled", "d.zip", "sub/x.jar"] {
        fs::write(mods.join(name), b"jar").unwrap();
    }
    assert_eq!(count_enabled_mods(&mods), Ok(2));
    let file = fixture.path().join("not-a-folder");
    fs::write(&file, b"").unwrap();
    assert!(count_enabled_mods(&file).is_err());
    #[cfg(windows)]
    {
        let alias = fixture.path().join("linked-mods");
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(alias.to_string_lossy().replace('/', r"\"))
            .arg(mods.to_string_lossy().replace('/', r"\"))
            .output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let counted = count_enabled_mods(&alias);
        let _ = fs::remove_dir(&alias);
        assert!(counted.is_err(), "a linked mods folder must not be followed");
    }
}

#[test]
fn a4_same_root_blocks_reserved_mod_install_before_writing_in_the_target() {
    let fixture = crate::state::SameRootFixture::new();
    let instance = &fixture.instance;
    let directory =
        resource_directory(&fixture.state.snapshot().unwrap(), &instance.version_id, Some(&instance.id), ResourceKind::Mod)
            .unwrap();
    assert!(!directory.exists());
    require_resource_stopped(&fixture.state, &instance.version_id, Some(&instance.id)).unwrap();
    fixture.mark_running();
    let request = ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "fixture-project".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: instance.version_id.clone(),
            instance_id: Some(instance.id.clone()),
            file_id: None, resource_version_id: None,
        },
    };
    let task_id = fixture.state.control.reserve_resource(request.clone()).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let result = with_reserved_resource_task(&fixture.state, &task_id, request, async {
                require_resource_stopped(&fixture.state, &instance.version_id, Some(&instance.id))?;
                // A fixture side effect represents the download/writer after preflight.
                fs::create_dir_all(&directory).unwrap();
                fs::write(directory.join("fixture.jar"), b"test resource").unwrap();
                Ok(())
            })
            .await;
            assert_eq!(result.unwrap_err().code, "instance.running");
        });
    assert!(!directory.exists(), "no installer artifact or staging directory");
}

#[test]
fn a4_pinned_create_writers_keep_reservation_preflight_and_same_root_order() {
    fn section(source: &str, marker: &str) -> String {
        let (_, tail) = source.split_once(marker).unwrap_or_else(|| panic!("missing {marker}"));
        crate::storage::executable_source(tail.split_once("\n}").unwrap_or_else(|| panic!("unterminated {marker}")).0)
    }
    fn ordered(body: &str, markers: &[&str]) {
        let mut remaining = body;
        for marker in markers {
            let (_, next) = remaining.split_once(marker).unwrap_or_else(|| panic!("missing or out of order: {marker}"));
            remaining = next;
        }
    }
    let mr = concat!(
        include_str!("../resources.rs"),
        include_str!("../resource_targets.rs"),
        include_str!("../resource_tasks.rs"),
    );
    let cf = include_str!("../curseforge.rs");
    ordered(&section(mr, "pub(crate) async fn with_reserved_resource_task<"), &[
        "claim_resource(id, request)", "wait_for_turn(&state.operation, id).await", "task.await",
    ]);
    ordered(&section(mr, "async fn create_with_modrinth("), &[
        "with_reserved_resource_task(", "let api = client(", "fetch_pinned_modrinth_version(",
        "validate_pinned_creation_pair(", "resource_transactions::preflight(", "install_loader_inner(",
        "create_resource_instance_then_install(", "require_resource_stopped(", "resource_target(",
        "resource_transactions::install(",
    ]);
    ordered(&section(cf, "pub(crate) async fn create_with_pinned_file("), &[
        "with_reserved_resource_task(", "let key = service_key(", "get_pinned_file(",
        "validate_pinned_creation_pair(", "prepare_install(", "install_loader_inner(",
        "create_resource_instance_then_install(", "require_resource_stopped(", "resource_target(",
        "resource_transactions::require_no_pending(", "install_prepared(",
    ]);
    ordered(&section(mr, "async fn create_resource_instance_then_install<"), &[
        "state.control.checkpoint().await", "create_instance_from_version_with_registration(",
        "data.pending_resource_creation =", "into_instance(request, &instance)",
        "bind_install_target(state, task,", "state.control.checkpoint().await", "install(instance.clone()).await",
    ]);
}

#[test]
fn a4_resource_writers_take_the_operation_lock_and_check_running_before_the_writer() {
    let modrinth = concat!(
        include_str!("../resources.rs"),
        include_str!("../local_resources.rs"),
        include_str!("../resource_updates.rs"),
        include_str!("../resource_tasks.rs"),
    );
    let curseforge = include_str!("../curseforge.rs");
    // Extend this table in C6 if installing an exact version adds a separate writer.
    const LOCK: &str = "let _operation = state.operation.lock().await;";
    // Installs into an existing instance run in the bodies that the one
    // request path dispatches to (run_resource_request).
    for (source, command, lock, writer) in [
        (modrinth, "async fn install_modrinth(", "with_reserved_resource_task(", "resource_transactions::install("),
        (modrinth, "pub(crate) async fn update_resource_for_state(", LOCK, "update_file("),
        (modrinth, "pub(crate) async fn update_resources_for_state(", "let operation = state.operation.clone().lock_owned().await;", "stage_updates("),
        (modrinth, "pub async fn rollback_resource_update(", LOCK, "resource_transactions::rollback("),
        (modrinth, "pub async fn clear_resource_update_history(", LOCK, "resource_history::clear("),
        (modrinth, "pub async fn toggle_resource(", "let _operation = state.local_game_operation(", "move_toggled_resource(&source, &target)"),
        (modrinth, "async fn delete_local_resources_inner(", LOCK, "delete_batch_using("),
        (modrinth, "async fn delete_local_resources_inner(", LOCK, "fs::remove_file("),
        (curseforge, "pub(crate) async fn install_curseforge(", "with_reserved_resource_task(", "let key = service_key("),
    ] {
        let (_, body) = source.split_once(command).unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let body = &crate::storage::executable_source(body);
        let lock = body.find(lock).expect(command);
        let guard = body
            .find("require_resource_stopped(")
            .and_then(|at| body[at..].find(", &version_id, instance_id.as_deref())?;").map(|end| (at, end)))
            .filter(|(_, end)| *end < 40)
            .map(|(at, _)| at)
            .expect(command);
        let write_or_network = body.find(writer).expect(command);
        assert!(lock < guard && guard < write_or_network, "{command}");
    }
    let (_, wrapper) = modrinth.split_once("pub(crate) async fn with_reserved_resource_task<").unwrap();
    let (wrapper, _) = wrapper.split_once("\n}").unwrap();
    let wrapper = &crate::storage::executable_source(wrapper);
    let turn = wrapper.find("let _operation = state.control.wait_for_turn(&state.operation, id).await?;").unwrap();
    // The named binding keeps the turn held until the task finishes.
    assert!(turn < wrapper.find("task.await").unwrap());
}

fn u2_delete_fixture(kind: ResourceKind) -> (crate::state::SameRootFixture, PathBuf) {
    let fixture = crate::state::SameRootFixture::new();
    let directory = resource_directory(
        &fixture.state.snapshot().unwrap(),
        &fixture.instance.version_id,
        Some(&fixture.instance.id),
        kind,
    )
    .unwrap();
    fs::create_dir_all(&directory).unwrap();
    (fixture, directory)
}

fn u2_delete_names(
    fixture: &crate::state::SameRootFixture,
    kind: ResourceKind,
    file_names: Vec<String>,
) -> AppResult<DeleteResourcesResult> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(delete_local_resources_inner(
            &fixture.state,
            fixture.instance.version_id.clone(),
            Some(fixture.instance.id.clone()),
            vec![DeleteResourceGroup { resource_type: kind.project_type().into(), file_names }],
        ))
}

fn u2_delete(
    fixture: &crate::state::SameRootFixture,
    kind: ResourceKind,
    names: &[&str],
) -> AppResult<DeleteResourcesResult> {
    u2_delete_names(fixture, kind, names.iter().map(|name| (*name).to_owned()).collect())
}

#[cfg(windows)]
fn u2_delete_directory_link(link: &Path, target: &Path) {
    // mklink is a command-line tool, so give it ordinary paths rather than
    // the verbatim form canonicalization produces.
    let link = crate::storage::to_process_path(link).unwrap();
    let target = crate::storage::to_process_path(target).unwrap();
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', r"\"))
        .arg(target.to_string_lossy().replace('/', r"\"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
fn u2_delete_directory_link(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn u2_remove_directory_link(link: &Path) {
    fs::remove_dir(link).unwrap();
}

#[cfg(unix)]
fn u2_remove_directory_link(link: &Path) {
    fs::remove_file(link).unwrap();
}

fn u2_pending_resource_transaction(directory: &Path) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let folder = directory
        .parent()
        .unwrap()
        .join(".launcher-resource-history")
        .join(directory.file_name().unwrap())
        .join(&id);
    fs::create_dir_all(folder.join("next")).unwrap();
    let journal = serde_json::json!({
        "id": id,
        "name": "Fixture transaction",
        "createdAt": "2026-01-01T00:00:00Z",
        "status": "staged",
        "directory": directory.to_string_lossy(),
        "projects": [],
        "beforeExists": false,
        "before": [],
        "after": [],
    });
    fs::write(folder.join("journal.json"), journal.to_string()).unwrap();
    id
}

#[test]
fn mixed_delete_checks_every_folder_before_committing() {
    let (fixture, mods) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(mods.join("keep.jar"), b"first").unwrap();
    let packs = fixture.game.join("resourcepacks");
    fs::create_dir_all(&packs).unwrap();
    let shaders = fixture.game.join("shaderpacks");
    fs::create_dir_all(&shaders).unwrap();
    fs::write(shaders.join("other.zip"), b"shader").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let delete = || runtime.block_on(delete_local_resources_inner(
        &fixture.state,
        fixture.instance.version_id.clone(),
        Some(fixture.instance.id.clone()),
        vec![
            DeleteResourceGroup { resource_type: "mod".into(), file_names: vec!["keep.jar".into()] },
            DeleteResourceGroup { resource_type: "shader".into(), file_names: vec!["other.zip".into()] },
            DeleteResourceGroup { resource_type: "resourcepack".into(), file_names: vec!["other.zip".into()] },
        ],
    ));
    assert!(delete().is_err());
    assert!(mods.join("keep.jar").exists(), "the first group was already deleted");
    fs::write(packs.join("other.zip"), b"second").unwrap();
    delete().unwrap();
    assert!(!mods.join("keep.jar").exists());
    assert!(!packs.join("other.zip").exists());
    assert!(!shaders.join("other.zip").exists());
}

#[test]
fn u2_delete_removes_enabled_and_disabled_files_for_every_resource_kind() {
    let expected = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
    for (kind, names) in [
        (ResourceKind::Mod, ["alpha.jar", "beta.jar.disabled", "keep.jar"]),
        (ResourceKind::ResourcePack, ["alpha.zip", "beta.zip.disabled", "keep.zip"]),
        (ResourceKind::Shader, ["alpha.zip", "beta.zip.disabled", "keep.zip"]),
    ] {
        let (fixture, directory) = u2_delete_fixture(kind);
        for name in names {
            fs::write(directory.join(name), b"fixture").unwrap();
        }
        let result = u2_delete(&fixture, kind, &names[..2]).unwrap();
        assert_eq!(result.deleted, expected(&names[..2]));
        for name in &names[..2] {
            assert!(!directory.join(name).exists(), "{name} was deleted");
        }
        assert!(directory.join(names[2]).exists(), "an unselected file is kept");
    }
}

#[cfg(windows)]
#[test]
fn a_finished_delete_waits_for_a_scanner_that_still_has_its_stage_open() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let path = directory.join("alpha.jar");
    fs::write(&path, b"first").unwrap();
    let scanner = std::cell::Cell::new(None);
    delete_batch_using(
        &fixture.state.data_dir.join("logs"),
        &[(path, ResourceKind::Mod)],
        &["alpha.jar".to_owned()],
        &HashSet::from(["mods"]),
        |from, to| {
            fs::rename(from, to)?;
            // Everything but delete is shared, as scanners open a folder.
            let open = fs::OpenOptions::new().read(true).share_mode(3)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(to.parent().unwrap())?;
            scanner.set(Some(std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                drop(open);
            })));
            Ok(())
        },
    ).unwrap();
    scanner.take().unwrap().join().unwrap();
    assert_eq!(crate::parts::file_count(&directory), 0);
}

#[cfg(windows)]
#[test]
fn delete_batch_restores_earlier_files_when_a_later_file_is_locked() {
    use std::os::windows::fs::OpenOptionsExt;
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("alpha.jar"), b"first").unwrap();
    fs::write(directory.join("beta.jar"), b"locked").unwrap();
    let locked = fs::OpenOptions::new().read(true).share_mode(1)
        .open(directory.join("beta.jar")).unwrap();
    let names = ["alpha.jar", "beta.jar"];
    assert!(u2_delete(&fixture, ResourceKind::Mod, &names).is_err());
    drop(locked);
    assert_eq!(fs::read(directory.join("alpha.jar")).unwrap(), b"first");
    assert_eq!(fs::read(directory.join("beta.jar")).unwrap(), b"locked");
    assert_eq!(crate::parts::file_count(&directory), 2);
    u2_delete(&fixture, ResourceKind::Mod, &names).unwrap();
    assert_eq!(crate::parts::file_count(&directory), 0);
}

fn c10_batch(directory: &Path, names: &[&str]) -> (Vec<(PathBuf, ResourceKind)>, Vec<String>) {
    let paths = names.iter().map(|name| (directory.join(name), ResourceKind::Mod)).collect();
    (paths, names.iter().map(|name| (*name).to_owned()).collect())
}

#[test]
fn follow_c10_conflicting_file_is_reported_in_the_launcher_log() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = interrupted_delete_stage(&directory);
    fs::write(directory.join("A.jar"), b"occupied").unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&fixture.state);
    let log = fs::read_to_string(fixture.state.data_dir.join("logs/launcher-current.log")).unwrap_or_default();
    assert!(log.contains(stage.file_name().unwrap().to_str().unwrap()) && log.contains("A.jar"), "{log}");
}

#[test]
fn c10_a_batch_deletion_stopped_midway_is_put_back_at_startup() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("A.jar"), b"first").unwrap();
    fs::write(directory.join("B.jar"), b"second").unwrap();
    let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
    let moves = std::sync::atomic::AtomicUsize::new(0);
    // The launcher exits after moving A.jar and before moving B.jar.
    let exited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
            if moves.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                panic!("the launcher exited");
            }
            crate::storage::publish_archive_file(from, to)
        })
    }));
    assert!(exited.is_err());
    assert!(!directory.join("A.jar").exists());
    crate::pack_cleanup::cleanup_stale_pack_staging(&fixture.state);
    assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"first", "the uncommitted deletion is put back");
    assert_eq!(fs::read(directory.join("B.jar")).unwrap(), b"second");
    assert_eq!(crate::parts::file_count(&directory), 2, "the stage is gone");
}

fn interrupted_delete_stage(directory: &Path) -> PathBuf {
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(stage.join("mods")).unwrap();
    fs::write(stage.join("mods/A.jar"), b"original").unwrap();
    fs::write(directory.join("B.jar"), b"second").unwrap();
    let record = DeleteIntent {
        files: ["A.jar", "B.jar"].into_iter()
            .map(|name| DeleteEntry { folder: "mods".into(), name: name.into() }).collect(),
    };
    write_delete_intent(&stage.join(DELETE_INTENT), &record).unwrap();
    stage
}

#[test]
fn deletion_publishes_only_complete_intents_and_reclaims_empty_stages() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(stage.join("mods")).unwrap();
    let intent = stage.join(DELETE_INTENT);
    fs::write(intent.with_extension("part"), b"{").unwrap();
    let record = DeleteIntent { files: vec![] };
    assert!(write_delete_intent(&intent, &record).is_err());
    assert!(!intent.exists());
    require_no_deletions(&fixture.game).unwrap();
    fs::write(stage.join("mods/A.jar"), b"user").unwrap();
    recover_interrupted_resources(&fixture.state);
    assert_eq!(fs::read(stage.join("mods/A.jar")).unwrap(), b"user");
    fs::remove_file(stage.join("mods/A.jar")).unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(!stage.exists());

    // Earlier versions wrote directly to the final name.
    fs::create_dir_all(stage.join("mods")).unwrap();
    fs::write(&intent, b"{").unwrap();
    fs::write(stage.join("mods/A.jar"), b"original").unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(intent.exists() && stage.join("mods/A.jar").is_file());
    fs::remove_file(stage.join("mods/A.jar")).unwrap();
    recover_interrupted_resources(&fixture.state);
    require_no_deletions(&fixture.game).unwrap();
    assert!(!stage.exists());

    // A scanner held the folders when the record was gone already.
    fs::create_dir_all(stage.join("mods")).unwrap();
    let other = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(other.join("mods")).unwrap();
    fs::write(other.join("note.txt"), b"user").unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(!stage.exists());
    assert!(other.join("mods").is_dir() && other.join("note.txt").is_file());
    fs::remove_dir_all(&other).unwrap();
}

#[test]
fn follow_c10_refresh_retries_after_reconnect_but_skips_busy_games() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = interrupted_delete_stage(&directory);
    let offline = fixture.root().join("disconnected");
    fs::rename(&fixture.game, &offline).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&fixture.state);
    fs::rename(offline, &fixture.game).unwrap();
    let busy = fixture.state.operation.try_lock().unwrap();
    crate::instance_scan::sync_version_instances_reporting(&fixture.state).unwrap();
    assert!(stage.is_dir());
    drop(busy);
    crate::instance_scan::sync_version_instances_reporting(&fixture.state).unwrap();
    assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"original");
    assert!(!stage.exists());
    let stage = interrupted_delete_stage(&directory);
    fs::remove_file(directory.join("A.jar")).unwrap();
    fixture.mark_running();
    crate::instance_scan::sync_version_instances_reporting(&fixture.state).unwrap();
    assert!(stage.is_dir() && !directory.join("A.jar").exists());
}

#[test]
fn follow_c10_unresolved_batch_blocks_launch_and_cross_folder_writes() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = interrupted_delete_stage(&directory);
    fs::write(directory.join("A.jar"), b"occupied").unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&fixture.state);
    assert!(resource_transactions::require_launch_ready(&fixture.game).is_err());
    assert!(resource_transactions::require_no_pending(&fixture.game.join("shaderpacks")).is_err());
    assert!(u2_delete(&fixture, ResourceKind::Mod, &["B.jar"]).is_err());
    assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"occupied");
    assert!(stage.join("mods/A.jar").is_file() && directory.join("B.jar").is_file());
}

#[test]
fn c10_an_unreadable_commit_phase_keeps_the_record_and_staged_file() {
    let (_fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(stage.join("mods")).unwrap();
    fs::write(stage.join("mods/A.jar"), b"staged").unwrap();
    let record = DeleteIntent {
        files: vec![DeleteEntry { folder: "mods".into(), name: "A.jar".into() }],
    };
    write_delete_intent(&stage.join(DELETE_INTENT), &record).unwrap();
    fs::create_dir(stage.join(DELETE_COMMITTED)).unwrap();
    assert!(recover_deletion(&stage).is_err());
    assert!(stage.join(DELETE_INTENT).is_file());
    assert!(stage.join("mods/A.jar").is_file());
    assert!(!directory.join("A.jar").exists());
}

#[test]
fn c10_the_startup_recovery_leaves_a_running_batch_deletion_alone() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("A.jar"), b"first").unwrap();
    fs::write(directory.join("B.jar"), b"second").unwrap();
    let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
    delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
        if to.ends_with("B.jar") {
            // Another launcher starts while this batch runs.
            recover_interrupted_resources(&fixture.state);
            assert!(!directory.join("A.jar").exists(), "a running batch is not put back");
        }
        crate::storage::publish_archive_file(from, to)
    })
    .unwrap();
    assert_eq!(crate::parts::file_count(&directory), 0);
}

#[cfg(windows)]
#[test]
fn c10_a_committed_batch_deletion_finishes_its_cleanup_at_startup() {
    use std::os::windows::fs::OpenOptionsExt;
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("A.jar"), b"first").unwrap();
    fs::write(directory.join("B.jar"), b"second").unwrap();
    let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
    let held = std::cell::RefCell::new(Vec::new());
    // A scanner keeps the staged B.jar open, so the cleanup cannot delete it.
    delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
        crate::storage::publish_archive_file(from, to)?;
        if to.ends_with("B.jar") {
            held.borrow_mut().push(fs::OpenOptions::new().read(true).share_mode(1).open(to)?);
        }
        Ok(())
    })
    .unwrap();
    let log = fs::read_to_string(fixture.state.data_dir.join("logs/launcher-current.log")).unwrap();
    assert!(log.contains(DELETE_STAGE_PREFIX) && log.contains("B.jar"));
    drop(held);
    assert!(!directory.join("A.jar").exists());
    assert!(!directory.join("B.jar").exists());
    crate::pack_cleanup::cleanup_stale_pack_staging(&fixture.state);
    assert!(!directory.join("B.jar").exists(), "a committed deletion is not undone");
    assert_eq!(crate::parts::file_count(&directory), 0, "the stage is reclaimed");
}

#[test]
fn committed_deletion_waits_for_restore_recovery() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = interrupted_delete_stage(&directory);
    fs::write(stage.join(DELETE_COMMITTED), b"").unwrap();
    let folder = fixture.state.data_dir.join("instance-backups/base");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("restore-in-progress.json");
    fs::write(&path, serde_json::json!({
        "token":uuid::Uuid::new_v4(), "before":{"gameDirectory":fixture.game},
        "after":{"gameDirectory":fixture.game}, "selected":{"id":uuid::Uuid::new_v4(),"manifestSha256":"test"}
    }).to_string()).unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(stage.join("mods/A.jar").is_file());
    fs::remove_file(path).unwrap();
    recover_interrupted_resources(&fixture.state);
    assert!(!stage.exists());
}

#[cfg(windows)]
#[test]
fn a_locked_unpublished_deletion_defers_updates_but_not_launch() {
    use std::os::windows::fs::OpenOptionsExt;
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(stage.join("mods")).unwrap();
    let part = stage.join(DELETE_INTENT).with_extension("part");
    fs::write(&part, b"{").unwrap();
    let state = Arc::new(fixture.state);
    let update = |scanner: Option<fs::File>| tauri::async_runtime::block_on(resource_transactions::stage_commit_checked(
        &state, &directory, "update", vec![], None, None, |_, _, _| true,
        move |next, _| async move {
            // Release after copying but before the directory swap.
            drop(scanner);
            fs::write(next.join("new.jar"), b"new").unwrap();
            Ok(())
        },
    ));
    // A scanner can prevent either opening for write or removal alone.
    for share in [1, 3] {
        let scanner = fs::OpenOptions::new().read(true).share_mode(share).open(&part).unwrap();
        resource_transactions::require_launch_ready(&fixture.game).unwrap();
        let error = update(Some(scanner)).unwrap_err();
        assert!(error.starts_with(crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX), "{error}");
        assert!(!directory.join("new.jar").exists());
    }
    let (id, ()) = update(None).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    resource_transactions::rollback(&directory, &id).unwrap();
    assert!(!stage.exists() && !directory.join("new.jar").exists());
}

#[test]
fn follow_retained_deletion_never_enters_an_update_inventory() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let stage = interrupted_delete_stage(&directory);
    fs::rename(directory.join("B.jar"), stage.join("mods/B.jar")).unwrap();
    fs::write(stage.join(DELETE_COMMITTED), b"").unwrap();
    let state = Arc::new(fixture.state);
    let (id, ()) = tauri::async_runtime::block_on(resource_transactions::stage_commit_checked(
        &state, &directory, "update", vec![], None, None, |_, _, _| true,
        |next, _| async move {
            fs::write(next.join("new.jar"), b"new").unwrap();
            Ok(())
        },
    )).unwrap();
    crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&state);
    resource_transactions::rollback(&directory, &id).unwrap();
    assert!(!stage.exists() && !directory.join("new.jar").exists());
}

#[test]
fn u2_delete_refuses_a_running_instance_or_same_root_game_without_deleting_any_file() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
    fixture.mark_running();
    let error = u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar"]).unwrap_err();
    assert_eq!(error.code, "instance.running");
    assert!(directory.join("alpha.jar").exists());
}

#[test]
fn u2_delete_refuses_a_pending_resource_transaction_without_deleting_any_file() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
    u2_pending_resource_transaction(&directory);
    let error = u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar"]).unwrap_err();
    assert_eq!(error.code, "resource.recoveryRequired");
    assert!(directory.join("alpha.jar").exists());
}

#[test]
fn u2_delete_refuses_linked_directory_or_file_without_deleting_any_file() {
    // The resource directory itself may not be a link.
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    let real = fixture.root().join("real-mods");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("keep.jar"), b"fixture").unwrap();
    fs::remove_dir(&directory).unwrap();
    u2_delete_directory_link(&directory, &real);
    assert!(u2_delete(&fixture, ResourceKind::Mod, &["keep.jar"]).is_err());
    assert!(real.join("keep.jar").exists());
    u2_remove_directory_link(&directory);

    // A linked member fails preflight before the valid files in the same
    // batch are removed.
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
    let outside = fixture.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("outside.jar"), b"fixture").unwrap();
    let linked_file = directory.join("linked.jar");
    u2_delete_directory_link(&linked_file, &outside);
    assert!(u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar", "linked.jar"]).is_err());
    assert!(directory.join("alpha.jar").exists());
    assert!(outside.join("outside.jar").exists());
    u2_remove_directory_link(&linked_file);
}

#[test]
fn u2_delete_refuses_traversal_non_resource_or_missing_files_without_partial_deletion() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
    fs::write(directory.join("notes.txt"), b"fixture").unwrap();
    fs::create_dir(directory.join("folder.jar")).unwrap();
    for names in [
        vec!["alpha.jar", "../outside.jar"],
        vec!["alpha.jar", "notes.txt"],
        vec!["alpha.jar", "missing.jar"],
        vec!["alpha.jar", "folder.jar"],
    ] {
        assert!(u2_delete(&fixture, ResourceKind::Mod, &names).is_err());
        assert!(directory.join("alpha.jar").exists(), "{names:?}");
        assert!(directory.join("notes.txt").exists(), "{names:?}");
        assert!(directory.join("folder.jar").is_dir(), "{names:?}");
    }
}

#[test]
fn u2_delete_deduplicates_case_insensitively_and_rejects_empty_or_oversized_batches() {
    let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
    fs::write(directory.join("Alpha.jar"), b"fixture").unwrap();
    fs::write(directory.join("Beta.jar"), b"fixture").unwrap();
    let result = u2_delete(
        &fixture,
        ResourceKind::Mod,
        &["Alpha.jar", "Beta.jar", "Alpha.jar", "alpha.JAR"],
    )
    .unwrap();
    assert_eq!(result.deleted, vec!["Alpha.jar".to_owned(), "Beta.jar".to_owned()]);
    assert!(!directory.join("Alpha.jar").exists());
    assert!(!directory.join("Beta.jar").exists());

    let empty = u2_delete(&fixture, ResourceKind::Mod, &[]).unwrap_err();
    assert!(empty.detail.unwrap_or_default().contains("选择"));
    let too_many: Vec<String> = (0..501).map(|index| format!("{index}.jar")).collect();
    let oversized = u2_delete_names(&fixture, ResourceKind::Mod, too_many).unwrap_err();
    assert!(oversized.detail.unwrap_or_default().contains("500"));
}

#[test]
fn u1264_curseforge_create_reservation_requires_the_exact_pinned_file() {
    let request = |file: Option<u64>| {
        let mut payload = serde_json::json!({
            "source": "curseforge", "projectId": "90210", "resourceType": "mod",
            "target": { "mode": "create", "gameVersion": "1.20.1", "loader": "quilt", "name": "Fixture" },
        });
        if let Some(file) = file { payload["target"]["fileId"] = file.into(); }
        serde_json::from_value::<ResourceRequest>(payload).expect("Create must retain the exact CurseForge file")
    };
    let old = request(Some(8675309));
    validate_resource_request(&old).unwrap();
    assert!(validate_resource_request(&request(None)).is_err());
    assert!(validate_resource_request(&request(Some(0))).is_err());
    assert!(validate_resource_request(&request(Some(u64::from(u32::MAX) + 1))).is_err());
    let control = crate::downloads::DownloadControl::default();
    let id = control.reserve_resource(old.clone()).unwrap();
    assert!(control.claim_resource(&id, request(None)).is_err());
    assert!(control.claim_resource(&id, request(Some(8675310))).is_err());
    control.claim_resource(&id, old.clone()).unwrap();
    assert!(control.claim_resource(&id, old).is_err());
}

#[test]
fn u1264_create_reservation_requires_the_exact_pinned_file() {
    let request = |pin: Option<&str>| {
        let mut payload = serde_json::json!({
            "source": "modrinth", "projectId": "fixture-project", "resourceType": "mod",
            "target": { "mode": "create", "gameVersion": "1.20.1", "loader": "quilt", "name": "Fixture" },
        });
        if let Some(pin) = pin {
            payload["target"]["resourceVersionId"] = serde_json::json!(pin);
        }
        serde_json::from_value::<ResourceRequest>(payload)
            .expect("Create must deserialize the selected historical version into the task identity")
    };
    let control = crate::downloads::DownloadControl::default();
    let old = request(Some("older-release"));
    validate_resource_request(&old).unwrap();
    let id = control.reserve_resource(old.clone()).unwrap();
    assert!(control.claim_resource(&id, request(None)).is_err());
    assert!(control.claim_resource(&id, request(Some("newer-release"))).is_err());
    control.claim_resource(&id, old.clone()).unwrap();
    assert!(control.claim_resource(&id, old).is_err());
}

#[test]
fn u1264_reserved_modrinth_version_is_part_of_the_single_use_claim() {
    let request = |pin: Option<&str>| {
        let mut value = serde_json::json!({
            "source":"modrinth", "projectId":"fixture-project", "resourceType":"mod",
            "target":{"mode":"existing", "versionId":"1.21.1", "instanceId":"fixture-instance"}
        });
        if let Some(pin) = pin {
            value["target"]["resourceVersionId"] = serde_json::json!(pin);
        }
        serde_json::from_value::<ResourceRequest>(value)
            .expect("resource version is explicit in the reservation contract")
    };

    let control = crate::downloads::DownloadControl::default();
    let pinned = request(Some("older-release"));
    let reservation = control.reserve_resource(pinned.clone()).unwrap();
    assert!(control.claim_resource(&reservation, request(None)).is_err());
    assert!(control.claim_resource(&reservation, request(Some("newer-release"))).is_err());
    control.claim_resource(&reservation, pinned.clone()).unwrap();
    assert!(control.claim_resource(&reservation, pinned).is_err());
}

#[test]
fn u1264_reservation_validates_the_pinned_identity_by_source() {
    let request = |source, file_id, pin| {
        serde_json::from_value::<ResourceRequest>(serde_json::json!({
            "source": source, "projectId": if source == "modrinth" {"example"} else {"123"},
            "resourceType":"mod",
            "target":{"mode":"existing", "versionId":"1.21.1",
                "fileId":file_id, "resourceVersionId":pin}
        }))
        .unwrap()
    };
    for args in [
        ("modrinth", Some(2_u64), None),
        ("curseforge", None, Some("historic")),
        ("modrinth", Some(2), Some("historic")),
        ("modrinth", None, Some("malformed/id")),
        ("curseforge", Some(u64::from(u32::MAX) + 1), None),
    ] {
        assert!(validate_resource_request(&request(args.0, args.1, args.2)).is_err());
    }
    for args in [
        ("modrinth", None, Some("historic")),
        ("curseforge", Some(2), None),
        ("modrinth", None, None),
        ("curseforge", None, None),
    ] {
        validate_resource_request(&request(args.0, args.1, args.2)).unwrap();
    }
}

fn pinned_fixture(id: &str, project: &str, game: &str, loader: &str, file: &str) -> Version {
    serde_json::from_value(serde_json::json!({
        "id": id, "project_id": project, "game_versions": [game], "loaders": [loader],
        "version_type": "release",
        "files": [{"filename": file, "url": "https://cdn.modrinth.com/fixture",
            "primary": true, "size": 1, "hashes": {"sha512": "0".repeat(128)}}]
    })).unwrap()
}

#[test]
fn u1264_pinned_validator_rejects_project_response_identity_loader_game_and_file_mismatches() {
    let check = |version| validate_pinned_version(
        version, "older", "project", ResourceKind::Mod, "1.21.1", Some("fabric"),
    );
    let wrong_project = check(pinned_fixture("older", "different", "1.21.1", "fabric", "a.jar"))
        .err().unwrap();
    assert_eq!(wrong_project.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
    let wrong_response = check(pinned_fixture("different", "project", "1.21.1", "fabric", "a.jar"))
        .err().unwrap();
    assert_eq!(wrong_response.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
    for (game, loader) in [("1.20.1", "fabric"), ("1.21.1", "forge")] {
        let error = check(pinned_fixture("older", "project", game, loader, "a.jar"))
            .err().unwrap();
        assert_eq!(error.code, "resource.noCompatibleVersion");
    }
    assert!(check(pinned_fixture("older", "project", "1.21.1", "fabric", "a.zip")).is_err());
    assert_eq!(check(pinned_fixture("older", "project", "1.21.1", "fabric", "a.jar")).unwrap().id, "older");
}

#[test]
fn u1264_pinned_plan_exposes_only_targets_compatible_with_the_requested_version() {
    let (root, state) = resource_fixture();
    let project = serde_json::from_value(serde_json::json!({
        "id":"fixture-project", "title":"Fixture resource", "project_type":"mod"
    })).unwrap();
    let versions = [
        pinned_fixture("older", "fixture-project", "1.20.1", "fabric", "old.jar"),
        pinned_fixture("newer", "fixture-project", "1.21.1", "fabric", "new.jar"),
    ];
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let target = |pin: Option<&str>| {
        let selected = if pin == Some("older") { &versions[..1] } else { versions.as_slice() };
        rt.block_on(resolve_plan(
            &state, &project, selected, ResourceKind::Mod, pin.is_some(),
            std::future::ready(Ok(serde_json::json!({"versions": [
                {"id": "1.21.1", "type":"release"}, {"id":"1.20.1", "type":"release"}
            ]}))),
        )).unwrap()
    };
    let all = target(None);
    assert!(all.targets.iter().any(|row| row.compatible && row.resource_version_id.as_deref() == Some("newer")));
    let old = target(Some("older"));
    assert!(!old.targets.iter().any(|row| row.compatible));
    assert_eq!(old.suggestion.unwrap().game_version, "1.20.1");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_conversion_directory_error_does_not_exhaust_suggested_names() {
    let (root, state) = resource_fixture();
    // An unavailable journal directory affects every name equally.
    fs::write(root.join("instance-conversions"), b"not a directory").unwrap();
    let project = serde_json::from_value(serde_json::json!({
        "id":"fixture-project", "title":"Pack", "project_type":"mod"
    })).unwrap();
    let versions = [pinned_fixture("one", "fixture-project", "1.21.1", "fabric", "a.jar")];
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let plan = rt.block_on(resolve_plan(
        &state, &project, &versions, ResourceKind::Mod, false,
        std::future::ready(Ok(serde_json::json!({"versions": [{"id": "1.21.1", "type":"release"}]}))),
    )).unwrap();
    let name = plan.suggestion.unwrap().name;
    let creation = resource_create_folder(&state, &name, "1.21.1");
    drop(state);
    cleanup_fixture(root);
    assert!(plan.targets.iter().any(|row| row.compatible));
    assert_eq!(name, "Pack");
    assert!(creation.is_err(), "creation must still verify availability");
}

#[test]
fn the_suggested_instance_name_can_be_used_as_it_is() {
    let (root, state) = resource_fixture();
    let versions = [pinned_fixture("one", "fixture-project", "1.21.1", "fabric", "a.jar")];
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for (title, pinned, expected_name) in [
        ("Chat: Heads?", false, "Chat- Heads-"),
        ("Fabric-Test", false, "Fabric-Test-2"),
        ("Fabric-Test", true, "Fabric-Test-2"),
    ] {
        let project = serde_json::from_value(serde_json::json!({
            "id":"fixture-project", "title":title, "project_type":"mod"
        })).unwrap();
        let name = rt.block_on(resolve_plan(
            &state, &project, &versions, ResourceKind::Mod, pinned,
            std::future::ready(Ok(serde_json::json!({"versions": [{"id": "1.21.1", "type":"release"}]}))),
        )).unwrap().suggestion.unwrap().name;
        assert_eq!(name, expected_name);
        assert_eq!(resource_create_folder(&state, &name, "1.21.1").unwrap(), name);
    }
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn u1264_pinned_install_uses_the_same_reserved_h06_and_journal_boundaries() {
    let (_, body) = include_str!("../resources.rs").split_once("async fn install_modrinth(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let reserve = body.find("with_reserved_resource_task(").unwrap();
    let h06 = body.find("require_resource_stopped(").unwrap();
    let validate = body.find("select_modrinth_install_version(").unwrap();
    let write = body.find("resource_transactions::install(").unwrap();
    assert!(reserve < h06 && h06 < validate && validate < write);
}

#[test]
fn discover_cancel_queued_own_task_without_touching_another_same_project() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (root, state) = resource_fixture();
        let guard = state.operation.lock().await;
        let request = |instance_id: &str| ResourceRequest {
            source: ResourceSource::Modrinth,
            project_id: "same-project".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: Some(instance_id.into()),
                file_id: None, resource_version_id: None,
            },
        };
        let existing = state.control.reserve_resource(request("running-instance")).unwrap();
        assert!(state.control.activate(&existing));
        let own = state.control.reserve_resource(request("waiting-instance")).unwrap();
        assert!(state.control.claim_resource(&own, request("running-instance")).is_err());
        {
            let started = with_reserved_resource_task(&state, &own, request("waiting-instance"), async {
                panic!("the cancelled request must not start");
                #[allow(unreachable_code)]
                Ok::<(), AppError>(())
            });
            tokio::pin!(started);
            assert!(futures_util::poll!(&mut started).is_pending(), "install must wait on the operation lock");
            assert!(state.control.claim_resource(&own, request("waiting-instance")).is_err(), "a claim is single-use");
            state.control.cancel(&own);
            let error = tokio::time::timeout(Duration::from_secs(1), started).await.unwrap().unwrap_err();
            assert_eq!(error.code, "download.cancelled");
        }
        assert_eq!(state.control.list().iter().find(|row| row.id == existing).unwrap().status, "running");
        assert_eq!(state.control.list().iter().find(|row| row.id == own).unwrap().status, "cancelled");
        state.control.finish(&existing, None);
        drop(guard);
        drop(state);
        cleanup_fixture(root);
    });
}

#[test]
fn aurora_all_resource_checks_are_cancellable_before_the_operation_lock() {
    let (root, state) = resource_fixture();
    tauri::async_runtime::block_on(async {
        let _guard = state.operation.lock().await;
        let check = |kind: &str| check_resource_updates_for_state(
            &state, "1.21".into(), Some("Aurora".into()), kind.to_owned(), CheckOwner::Library,
        );
        let mut pending = std::pin::pin!(futures_util::future::join_all(
            ["mod", "resourcepack", "shader"].map(check)
        ));
        assert!(futures_util::poll!(&mut pending).is_pending());
        assert_eq!(state.control.list().len(), 3);
        let active = state.control.begin("resource-check", "instance:Aurora", "Aurora").unwrap();
        let mut running = std::pin::pin!(state.control.during_cancellable_io(std::future::pending::<()>()));
        assert!(futures_util::poll!(&mut running).is_pending());
        let turn = crate::downloads::TurnReservations::default();
        let mut assistant = std::pin::pin!(check_resource_updates_for_state(
            &state, "1.21".into(), Some("Aurora".into()), "mod".into(), CheckOwner::Assistant(Some(&turn)),
        ));
        assert!(futures_util::poll!(&mut assistant).is_pending());
        state.control.cancel_resource_checks(&check_target("1.21", Some("Aurora-2")));
        assert_eq!(state.control.list().len(), 5);
        assert!(futures_util::poll!(&mut running).is_pending());
        state.control.cancel_resource_checks(&check_target("1.21", Some("Aurora")));
        assert_eq!(running.await.unwrap_err(), CANCELLED);
        assert!(state.control.finish(&active, Some(CANCELLED)));
        assert!(futures_util::poll!(&mut assistant).is_pending());
        turn.cancel();
        assert!(assistant.await.is_err());
        assert!(pending.await.iter().all(Result::is_err));
        assert!(state.control.list().is_empty());
    });
    drop(state);
    cleanup_fixture(root);
}

fn resource_fixture() -> (PathBuf, Arc<LauncherState>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/resource-tests")
        .join(uuid::Uuid::new_v4().to_string());
    for (id, metadata) in [
        (
            "fabric-test",
            serde_json::json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}],"launcherMetadata":{"loaderVersion":"0.16.9"}}),
        ),
        ("1.21.1", serde_json::json!({"id":"1.21.1"})),
    ] {
        let directory = root.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    let state = Arc::new(LauncherState::test_fixture(
        root.clone(),
        Persisted {
            config: crate::models::Config {
                game_directory: root.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    ));
    (root, state)
}

fn cleanup_fixture(root: PathBuf) {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
    assert!(
        root.is_absolute()
            && root.starts_with(parent)
            && root.file_name().unwrap().to_string_lossy().len() == 36
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resource_list_skips_a_vanished_entry() {
    let (root, state) = resource_fixture();
    let path = root.join("temporary.jar");
    fs::write(&path, b"temporary").unwrap();
    fs::remove_file(&path).unwrap();
    let row = local_resource(path, ResourceKind::Mod);
    drop(state);
    cleanup_fixture(root);
    assert!(row.unwrap().is_none());
}

#[cfg(windows)]
#[test]
fn toggle_preserves_a_destination_created_while_the_source_is_locked() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("a.jar.disabled");
    let target = directory.join("a.jar");
    fs::write(&source, b"disabled").unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&source).unwrap();
    let runtime = c8_runtime();
    let appeared = target.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        fs::write(appeared, b"external").unwrap();
        drop(lock);
    });
    let result = runtime.block_on(toggle_resource_for_state(
        &state, "fabric-test".into(), None, "mod".into(), "a.jar.disabled".into(),
    ));
    writer.join().unwrap();
    let files = (fs::read(&source), fs::read(&target));
    drop(state);
    cleanup_fixture(root);
    assert_eq!(files.0.unwrap(), b"disabled");
    assert_eq!(files.1.unwrap(), b"external");
    let error = expected(result.err().unwrap());
    assert_eq!(error.code, "resource.sameName");
    assert_eq!(error.params["file"], "a.jar");
}

#[test]
fn cancelled_loader_registers_no_instance_and_finishes_cancelled() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "创建并安装").unwrap();
    state.control.cancel(&task);
    let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
        &state,
        &task,
        "Example".into(),
        "fabric-test".into(),
        None,
        |_| async { panic!("cancelled install must not start") },
    ));
    let error = result.err().unwrap();
    assert_eq!(error.code, "download.cancelled");
    finish_resource_task(&state, &task, Some(&error));
    assert!(state.snapshot().unwrap().instances.is_empty());
    assert!(!root.join("instances").exists());
    let jobs = state.control.list();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].status, "cancelled");
    assert_eq!(jobs[0].kind, "resource");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn resource_creation_records_the_instance_in_history() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "Install").unwrap();
    let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
        &state, &task, "Example".into(), "fabric-test".into(), None,
        |_| async { Ok(ResourceInstall {
            name: "Example".into(), file_name: "file.jar".into(), path: "mods/file.jar".into(),
            warning: None, update_id: None, dependency_count: 0, changed_count: 1, already_installed: false,
            kept_files: Vec::new(),
            batch_plan: Default::default(),
            verified_updates: Vec::new(),
        }) },
    )).unwrap();
    finish_resource_task(&state, &task, None);
    let job = &state.control.list()[0];
    assert_eq!(job.result_instance_id.as_ref(), Some(&result.instance.id));
    assert_eq!(job.result_game_folder.as_ref(), Some(&result.instance.game_folder));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn cancellation_after_creation_keeps_instance_and_finishes_cancelled() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "创建并安装").unwrap();
    let install_state = state.clone();
    let install_task = task.clone();
    let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
        &state,
        &task,
        "Example".into(),
        "fabric-test".into(),
        None,
        move |_| async move {
            install_state.control.cancel(&install_task);
            install_state.control.checkpoint().await?;
            panic!("cancelled resource install must stop")
        },
    ));
    let error = result.err().unwrap();
    assert_eq!(error.code, "resource.installAfterCreate");
    assert_eq!(error.params["causeCode"], "download.cancelled");
    let instances = state.snapshot().unwrap().instances;
    assert_eq!(instances.len(), 1);
    assert_eq!(error.params["instanceId"], instances[0].id);
    assert_eq!(error.params["instanceName"], "Example");
    assert_eq!(error.params["versionId"], "Example");
    assert!(Path::new(&instances[0].game_directory).is_dir());
    finish_resource_task(&state, &task, Some(&error));
    assert_eq!(state.control.list().len(), 1);
    assert_eq!(state.control.list()[0].status, "cancelled");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn resource_failure_keeps_created_instance_and_retry_identity() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "创建并安装").unwrap();
    let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
        &state,
        &task,
        "Example".into(),
        "fabric-test".into(),
        None,
        |_| async { Err(expected("磁盘写入失败")) },
    ));
    let error = result.err().unwrap();
    assert_eq!(error.code, "resource.installAfterCreate");
    assert_eq!(error.detail.as_deref(), Some("磁盘写入失败"));
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    assert_eq!(
        error.params["instanceId"],
        state.snapshot().unwrap().instances[0].id
    );
    finish_resource_task(&state, &task, Some(&error));
    assert_eq!(state.control.list()[0].status, "failed");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn creating_a_resource_instance_does_not_complete_the_task_during_preparation() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "Fixture").unwrap();
    let progress = ResourceProgress::new(None, "fabric-test");
    progress.stage(&state, "resource-loader", "Prepare");
    progress.emit(&state, "download", 4, 10, 80, 200, "Game");
    progress.emit(&state, "complete", 10, 10, 200, 200, "Game finished");
    let job = task_row(&state, &task);
    assert_eq!(job.stage, "resource-loader");
    assert_eq!((job.completed, job.total, job.bytes_completed, job.bytes_total), (4, 10, 80, 200));
    progress.stage(&state, "resource-create", "Create");
    let job = task_row(&state, &task);
    assert_eq!((job.stage.as_str(), job.total, job.bytes_total), ("resource-create", 0, 0));
    progress.begin_plan(&state, [(10, true), (20, false)].into_iter()).unwrap();
    for bytes in [12, 4] {
        progress.emit(&state, "resource-download", 0, 1, bytes, 20, "Transfer");
        let row = task_row(&state, &task);
        assert_eq!(row.bytes_completed, 22);
        assert_eq!(row.remaining_bytes, Some(20 - bytes));
    }
    progress.emit(&state, "resource-download", 1, 1, 20, 20, "Verified");
    progress.stage(&state, "resource-commit", "Commit");
    assert_eq!(task_row(&state, &task).bytes_completed, 30);
    finish_resource_task(&state, &task, None);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn resource_progress_records_stages_and_bytes_in_the_same_task() {
    let (root, state) = resource_fixture();
    let task = state.control.begin("resource", "project", "创建并安装").unwrap();
    let progress = ResourceProgress::new(None, "fabric-test");
    progress.stage(&state, "resource-loader", "安装加载器");
    progress.emit(
        &state,
        "resource-download",
        0,
        1,
        12,
        24,
        "下载 example.jar",
    );
    let job = &state.control.list()[0];
    assert_eq!(job.id, task);
    assert_eq!(job.kind, "resource");
    assert_eq!(job.stage, "resource-download");
    assert_eq!((job.bytes_completed, job.bytes_total), (12, 24));
    progress.emit(&state, "complete", 1, 1, 24, 24, "资源安装完成");
    finish_resource_task(&state, &task, None);
    assert_eq!(state.control.list().len(), 1);
    assert_eq!(state.control.list()[0].status, "completed");
    drop(state);
    cleanup_fixture(root);
}

fn version_only_fixture() -> (PathBuf, Arc<LauncherState>) {
    let (root, state) = resource_fixture();
    state
        .update(|data| {
            data.instances.push(Instance {
                id: "shared-fabric".into(),
                name: "Shared Fabric".into(),
                version_id: "fabric-test".into(),
                game_directory: root.to_string_lossy().into_owned(),
                game_folder: root.to_string_lossy().into_owned(),
                kind: "version".into(),
                isolated: false,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    (root, state)
}

#[test]
fn version_only_resource_writes_and_recovery_refuse_a_pending_restore() {
    let (root, state) = version_only_fixture();
    let folder = root.join("instance-backups/shared-fabric");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("restore-in-progress.json"), b"interrupted").unwrap();
    let id = u2_pending_resource_transaction(&root.join("mods"));
    let write = require_resource_stopped(&state, "fabric-test", None);
    let recover = recover_resource_update_inner(
        &state, "fabric-test", None, ResourceKind::Mod, &id, &[],
    );
    drop(state);
    cleanup_fixture(root);
    assert_eq!(write.unwrap_err().code, "instance.restorePending");
    assert_eq!(recover.err().unwrap().code, "instance.restorePending");
}

#[test]
fn m5_a_version_only_resource_target_uses_the_stored_isolation() {
    let (root, state) = version_only_fixture();
    let data = state.snapshot().unwrap();
    let directory =
        resource_directory(&data, "fabric-test", None, ResourceKind::Mod).unwrap();
    assert_eq!(
        directory,
        root.join("mods"),
        "a version-only request must use the shared instance, not the global flag"
    );
    require_target_stopped(&state, "fabric-test", None).unwrap();
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn m5_planner_targets_only_visible_instances_of_the_active_folder() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let active = holder.path().join("active");
    let other = holder.path().join("other");
    for (root, base) in [(&active, "1.21.1"), (&other, "1.20.1")] {
        for (id, metadata) in [
            (
                "fabric-test",
                serde_json::json!({"id":"fabric-test","inheritsFrom":base,"mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}),
            ),
            (base, serde_json::json!({"id": base, "mainClass": "net.minecraft.client.main.Main"})),
        ] {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
            fs::write(directory.join(format!("{id}.jar")), b"jar").unwrap();
        }
    }
    let mut config = crate::models::Config {
        game_directory: active.to_string_lossy().into_owned(),
        game_folders: vec![
            crate::models::GameFolder { path: active.to_string_lossy().into_owned(), label: "A".into(), active: true, ..Default::default() },
            crate::models::GameFolder { path: other.to_string_lossy().into_owned(), label: "B".into(), active: false, ..Default::default() },
        ],
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted {
            config,
            instances: vec![
                Instance {
                    id: "visible".into(), name: "Visible".into(), version_id: "fabric-test".into(),
                    game_directory: active.join("versions/fabric-test").to_string_lossy().into_owned(),
                    game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                    isolated: true, ..Default::default()
                },
                Instance {
                    id: "hidden".into(), name: "Hidden".into(), version_id: "fabric-test".into(),
                    game_directory: active.join("mods-hidden").to_string_lossy().into_owned(),
                    game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                    hidden: true, isolated: true, ..Default::default()
                },
                Instance {
                    id: "missing".into(), name: "Missing".into(), version_id: "fabric-test".into(),
                    game_directory: active.join("mods-missing").to_string_lossy().into_owned(),
                    game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                    folder_missing_since: Some("2026-01-01T00:00:00Z".into()), ..Default::default()
                },
                Instance {
                    id: "other-folder".into(), name: "Other".into(), version_id: "fabric-test".into(),
                    game_directory: other.join("versions/fabric-test").to_string_lossy().into_owned(),
                    game_folder: other.to_string_lossy().into_owned(), kind: "version".into(),
                    isolated: true, ..Default::default()
                },
            ],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let candidates = target_candidates(&state).unwrap();
    let instances: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.kind == "instance")
        .map(|candidate| candidate.instance_id.clone().unwrap())
        .collect();
    assert_eq!(instances, vec!["visible"]);
    let visible = candidates
        .iter()
        .find(|candidate| candidate.instance_id.as_deref() == Some("visible"))
        .unwrap();
    assert_eq!(visible.game_version.as_deref(), Some("1.21.1"));
    assert_eq!(visible.loader.as_deref(), Some("fabric"));
    drop(state);
}

#[test]
fn planner_candidates_resolve_inherited_metadata_and_version_directories() {
    let (root, state) = resource_fixture();
    let instance =
        crate::instance_creation::create_instance_inner(&state, "Imported".into(), "fabric-test".into())
            .unwrap();
    state
        .update(|data| {
            data.instances[0].loader.clear();
            Ok(())
        })
        .unwrap();
    let context = resource_context(&state, &instance.version_id, Some(&instance.id)).unwrap();
    assert_eq!(context.game_version, "1.21.1");
    assert_eq!(context.loader.as_deref(), Some("fabric"));
    let candidates = target_candidates(&state).unwrap();
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.instance_id.as_deref() == Some(&instance.id))
        .unwrap();
    assert_eq!(candidate.game_version.as_deref(), Some("1.21.1"));
    assert_eq!(candidate.loader.as_deref(), Some("fabric"));
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.kind == "version" && candidate.version_id == "fabric-test"),
        "a pre-existing loader parent stays a visible instance"
    );
    assert!(candidates
        .iter()
        .any(|candidate| candidate.kind == "version" && candidate.version_id == "1.21.1"));
    let error = resource_target(&state, "not-installed", None, ResourceKind::ResourcePack)
        .err()
        .unwrap();
    assert_eq!(error.code, "resource.versionMissing");
    assert_eq!(error.params["versionId"], "not-installed");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn planner_keeps_each_instance_but_omits_its_shared_version_directory() {
    let (root, state) = resource_fixture();
    for name in ["First", "Second"] {
        crate::instance_creation::create_instance_inner(&state, name.into(), "fabric-test".into())
            .unwrap();
    }
    let candidates = target_candidates(&state).unwrap();
    assert_eq!(candidates.len(), 4);
    assert_eq!(
        candidates
            .iter()
            .filter(|row| row.kind == "instance")
            .count(),
        2
    );
    let mut versions: Vec<_> = candidates
        .iter()
        .filter(|row| row.kind == "version")
        .map(|row| row.version_id.as_str())
        .collect();
    versions.sort();
    assert_eq!(versions, ["1.21.1", "fabric-test"]);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn resolve_targets_keeps_compatible_rows_when_the_manifest_fetch_fails() {
    let (root, state) = resource_fixture();
    let instance = crate::instance_creation::create_instance_inner(
        &state,
        "Existing Fabric".into(),
        "fabric-test".into(),
    )
    .unwrap();
    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "fixture-project", "title": "Fixture", "project_type": "mod"
    }))
    .unwrap();
    let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
        "id": "fixture-version", "project_id": "fixture-project", "game_versions": ["1.21.1"],
        "loaders": ["fabric"], "version_type": "release", "files": []
    }]))
    .unwrap();
    for manifest in [
        Err("offline fixture".to_string()),
        Ok(serde_json::json!({"versions": "invalid fixture"})),
    ] {
        let plan = tauri::async_runtime::block_on(resolve_resource_targets_inner(
            &state,
            &project,
            &versions,
            ResourceKind::Mod,
            std::future::ready(manifest),
        ))
        .expect("missing official metadata must not block an already compatible target");
        assert!(plan.suggestion.is_none());
        assert!(plan.unsupported_reason.is_none());
        assert_eq!(
            plan.targets
                .iter()
                .filter(|row| row.compatible)
                .map(|row| (
                    row.instance_id.as_deref(),
                    row.resource_version_id.as_deref()
                ))
                .collect::<Vec<_>>(),
            [
                (Some(instance.id.as_str()), Some("fixture-version")),
                (None, Some("fixture-version")),
            ]
        );
        assert_eq!(
            serde_json::to_value(plan).unwrap()["manifestUnavailable"],
            true
        );
    }
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn resolve_targets_explains_a_missing_manifest_without_compatible_rows() {
    let (root, state) = resource_fixture();
    let project: Project = serde_json::from_value(serde_json::json!({
        "id": "fixture-project", "title": "Fixture", "project_type": "mod"
    }))
    .unwrap();
    let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
        "id": "snapshot-version", "game_versions": ["26.1-snapshot-1"],
        "loaders": ["fabric"], "version_type": "release", "files": []
    }]))
    .unwrap();
    let plan = tauri::async_runtime::block_on(resolve_resource_targets_inner(
        &state,
        &project,
        &versions,
        ResourceKind::Mod,
        std::future::ready(Err("offline fixture".into())),
    ))
    .unwrap();
    assert!(plan.targets.iter().all(|row| !row.compatible));
    assert!(plan.suggestion.is_none());
    assert_eq!(
        plan.unsupported_reason.as_deref(),
        Some("manifestUnavailable")
    );
    assert_eq!(
        serde_json::to_value(plan).unwrap()["manifestUnavailable"],
        true
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn explicit_recovery_refuses_a_running_version_directory_without_moving_files() {
    let (root, state) = resource_fixture();
    let data = state.snapshot().unwrap();
    let game_directory =
        crate::instance_paths::game_directory(&data.config, "fabric-test", None).unwrap();
    let directory = resource_directory(&data, "fabric-test", None, ResourceKind::Mod).unwrap();
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("mod.jar"), b"original").unwrap();
    let before = crate::file_inventory::collect_files(&directory).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = game_directory
        .join(".launcher-resource-history")
        .join("mods")
        .join(&id);
    fs::create_dir_all(&transaction).unwrap();
    fs::rename(&directory, transaction.join("before")).unwrap();
    fs::create_dir_all(transaction.join("next")).unwrap();
    fs::write(transaction.join("next/mod.jar"), b"new").unwrap();
    let after = crate::file_inventory::collect_files(&transaction.join("next")).unwrap();
    fs::write(
        transaction.join("journal.json"),
        serde_json::to_vec(&serde_json::json!({
            "id": id, "name": "Recovery fixture", "createdAt": "2026-11-16T00:00:00Z",
            "directory": directory, "projects": [], "status": "committing",
            "beforeExists": true, "before": before, "after": after,
        }))
        .unwrap(),
    )
    .unwrap();
    let games = [crate::running_games::RunningGame {
        game_id: "fixture-game".into(),
        pid: 7,
        version_id: "another-view".into(),
        instance_id: None,
        game_directory: game_directory.to_string_lossy().into_owned(),
        started_at: "now".into(),
        patched_lwjgl: None,
        library_root: String::new(),
    }];
    let error = recover_resource_update_inner(
        &state,
        "fabric-test",
        None,
        ResourceKind::Mod,
        &id,
        &games,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "resource.recoveryRunning");
    assert!(!directory.exists());
    assert_eq!(
        fs::read(transaction.join("before/mod.jar")).unwrap(),
        b"original"
    );
    assert_eq!(fs::read(transaction.join("next/mod.jar")).unwrap(), b"new");

    let result =
        recover_resource_update_inner(&state, "fabric-test", None, ResourceKind::Mod, &id, &[])
            .unwrap();
    assert_eq!(result.status, "recovered");
    assert_eq!(fs::read(directory.join("mod.jar")).unwrap(), b"original");
    assert_eq!(fs::read(transaction.join("next/mod.jar")).unwrap(), b"new");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn running_version_directory_protects_shared_game_files() {
    let (root, state) = resource_fixture();
    let mut data = state.snapshot().unwrap();
    data.config.version_isolation = true;
    let directory =
        crate::instance_paths::game_directory(&data.config, "fabric-test", None).unwrap();
    let games = vec![crate::running_games::RunningGame {
        game_id: "fixture-game".into(),
        pid: 7,
        version_id: "fabric-test".into(),
        instance_id: None,
        game_directory: directory.to_string_lossy().into_owned(),
        started_at: "now".into(),
        patched_lwjgl: None,
        library_root: String::new(),
    }];
    assert!(target_running(&data, "fabric-test", None, &games));
    assert!(!target_running(&data, "1.21.1", None, &games));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn dependency_preflight_rejects_unverifiable_required_dependency_before_creation() {
    let (root, state) = resource_fixture();
    let version: Version = serde_json::from_value(serde_json::json!({
        "id":"example-version", "project_id":"example", "game_versions":["1.21.1"], "loaders":["fabric"],
        "dependencies":[{"dependency_type":"required"}],
        "files":[{"filename":"example.jar","url":"https://cdn.modrinth.com/example.jar","primary":true,"size":3,"hashes":{"sha512":"a".repeat(128)}}]
    })).unwrap();
    let error = tauri::async_runtime::block_on(resource_transactions::preflight(
        &state,
        state.client().unwrap(),
        version,
        "1.21.1",
        Some("fabric"),
        ResourceKind::Mod,
    ))
    .unwrap_err();
    assert!(error.contains("必需前置没有可核验"));
    assert!(state.snapshot().unwrap().instances.is_empty());
    assert!(!root.join("instances").exists());
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn project_details_without_target_or_with_vanilla_keep_browsable_versions() {
    for context in [
        None,
        Some(ResourceContext {
            game_version: "1.21.1".into(),
            loader: None,
        }),
    ] {
        let project: Project = serde_json::from_value(serde_json::json!({
            "id":"example", "title":"Example", "project_type":"mod", "versions":["version-id-not-game"]
        })).unwrap();
        let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
            "id":"version-id-not-game", "project_id":"example", "game_versions":["1.21.1"], "loaders":["fabric"], "files":[]
        }])).unwrap();
        let details = modrinth_details(project, versions, context.as_ref());
        assert_eq!(details.versions.len(), 1);
        assert!(!details.versions[0].compatible);
        assert_eq!(details.project.versions, ["1.21.1"]);
    }
}

#[test]
fn vanilla_mod_target_returns_structured_loader_required() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    let version = root.join("versions/1.21.1");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
    let state = LauncherState::test_fixture(
        root.clone(),
        Persisted {
            config: crate::models::Config {
                game_directory: root.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let error = resource_target(&state, "1.21.1", None, ResourceKind::Mod)
        .err()
        .unwrap();
    let value = serde_json::to_value(error).unwrap();
    assert_eq!(value["code"], "resource.loaderRequired");
    assert_eq!(value["params"]["versionId"], "1.21.1");
    assert!(root.starts_with(parent));
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn interrupted_modrinth_downloads_retry_with_a_clean_temporary_file() {
    run_interrupted_download_case(None);
}

#[test]
fn m04_cancelling_stalled_modrinth_headers_releases_the_owned_part() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let directory = root.join("mods");
        let state = LauncherState::test_fixture(
            root.join("data"),
            Persisted::default(),
            crate::storage::test_client(),
        );
        let client = reqwest::Client::builder().no_proxy()
            .resolve("cdn.modrinth.com", address)
            .timeout(Duration::from_secs(3)).build().unwrap();
        let file = ResourceFile {
            filename: "fixture.jar".into(),
            url: format!("http://cdn.modrinth.com:{}/fixture.jar", address.port()),
            primary: true,
            size: 3,
            hashes: FileHashes { sha512: format!("{:x}", Sha512::digest(b"abc")) },
        };
        let (seen, requested) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            configure_download_fixture_stream(&stream).unwrap();
            assert!(read_download_fixture_request(&mut stream).unwrap().starts_with(b"GET /fixture.jar"));
            seen.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let task = state.control.begin("resource", "example", "Fixture").unwrap();
        let mut download = Box::pin(download_verified_progress(
            &state, &file, &directory, None, ResourceKind::Mod, client, None,
        ));
        let cancel = async {
            tokio::time::timeout(Duration::from_secs(2), requested).await.unwrap().unwrap();
            state.control.cancel(&task);
        };
        use futures_util::future::{select, Either};
        match select(download.as_mut(), Box::pin(cancel)).await {
            Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
            Either::Right(((), _)) => {}
        };
        let result = tokio::time::timeout(Duration::from_millis(500), &mut download).await;
        let timed_out = result.is_err();
        let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
        let part_left = fs::read_dir(&directory).unwrap().flatten().any(|entry| {
            entry.path().extension().is_some_and(|extension| extension == "part")
        });
        release.send(()).unwrap();
        server.join().unwrap();
        if timed_out {
            let _ = download.as_mut().await;
        }
        let installed = directory.join(&file.filename).exists();
        eprintln!("M04_MODRINTH promptly_cancelled={promptly_cancelled} part_left={part_left} installed={installed}");
        drop(download);
        drop(state);
        fs::remove_dir_all(root).unwrap();
        assert!(promptly_cancelled);
        assert!(!part_left && !installed);
    });
}

#[test]
fn interrupted_modrinth_downloads_have_independent_parallel_fixtures() {
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let workers: Vec<_> = (0..3)
        .map(|_| {
            let barrier = barrier.clone();
            std::thread::spawn(move || run_interrupted_download_case(Some(barrier)))
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(
        results
            .iter()
            .map(|result| result.0)
            .collect::<HashSet<_>>()
            .len(),
        3
    );
    assert_eq!(
        results
            .iter()
            .map(|result| &result.1)
            .collect::<HashSet<_>>()
            .len(),
        3
    );
}

fn run_interrupted_download_case(start: Option<Arc<std::sync::Barrier>>) -> (u16, PathBuf) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    let directory = root.join("mods");
    let state = Arc::new(LauncherState::test_fixture(
        root.join("data"),
        Persisted::default(),
        crate::storage::test_client(),
    ));
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve("cdn.modrinth.com", address)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let file = ResourceFile {
        filename: "retry.jar".into(),
        url: format!("http://cdn.modrinth.com:{}/retry.jar", address.port()),
        primary: true,
        size: 6,
        hashes: FileHashes {
            sha512: format!("{:x}", Sha512::digest(b"abcdef")),
        },
    };
    let task = state.control.begin("resource", "example", "下载资源").unwrap();
    let progress = ResourceProgress::new(None, "1.21.1");
    if let Some(barrier) = start {
        barrier.wait();
    }
    // Start the unchanged serving deadline after state/client construction;
    // preparing independent clients under Cargo load is not HTTP work.
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut served = 0;
        while served < 3 {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    configure_download_fixture_stream(&stream).unwrap();
                    let request = match read_download_fixture_request(&mut stream) {
                        Ok(request) => request,
                        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                            continue
                        }
                        Err(error) => panic!("local request headers failed: {error}"),
                    };
                    assert!(request.starts_with(b"GET /retry.jar HTTP/1.1\r\n"));
                    let response = if served < 2 {
                        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nab"
                    } else {
                        "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabcdef"
                    };
                    std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
                    served += 1;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "download retry timed out after {served} complete requests"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("local download fixture failed: {error}"),
            }
        }
        served
    });
    let downloaded = tauri::async_runtime::block_on(download_verified_progress(
        &state,
        &file,
        &directory,
        None,
        ResourceKind::Mod,
        client,
        Some(&progress),
    ))
    .unwrap();
    assert_eq!(server.join().unwrap(), 3);
    assert_eq!(fs::read(downloaded).unwrap(), b"abcdef");
    let job = &state.control.list()[0];
    assert_eq!(job.id, task);
    assert_eq!(job.stage, "resource-download");
    assert_eq!((job.bytes_completed, job.bytes_total), (6, 6));
    assert_eq!(crate::parts::file_count(&directory), 1);
    drop(state);
    cleanup_fixture(root.clone());
    (address.port(), root)
}

fn configure_download_fixture_stream(stream: &std::net::TcpStream) -> std::io::Result<()> {
    // Winsock inherits the listener's nonblocking mode. A read timeout
    // alone does not restore the blocking HTTP-header reads used here.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))
}

#[test]
fn download_fixture_accepted_stream_waits_for_delayed_headers() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut accepted, _) = listener.accept().unwrap();
    configure_download_fixture_stream(&accepted).unwrap();
    let (release, start) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        start.recv_timeout(Duration::from_secs(3)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::io::Write::write_all(
            &mut client,
            b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n",
        )
        .unwrap();
    });
    let begin = std::time::Instant::now();
    release.send(()).unwrap();
    let request = read_download_fixture_request(&mut accepted);
    let elapsed = begin.elapsed();
    writer.join().unwrap();
    assert_eq!(
        request.expect("an accepted stream must wait for a request within its read timeout"),
        b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n"
    );
    assert!(elapsed >= Duration::from_millis(100));
}

fn read_download_fixture_request(reader: &mut impl std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut request = Vec::new();
    let mut bytes = [0; 2048];
    loop {
        let count = reader.read(&mut bytes)?;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete HTTP request",
            ));
        }
        if request.len() + count > 8192 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "fixture request headers too large",
            ));
        }
        request.extend_from_slice(&bytes[..count]);
        if request.windows(4).any(|part| part == b"\r\n\r\n") {
            return Ok(request);
        }
    }
}

#[test]
fn download_fixture_request_waits_for_fragmented_http_headers() {
    let mut request = std::io::Cursor::new(b"GET /retry.jar HTTP/1.1\r\n".as_slice()).chain(
        std::io::Cursor::new(b"Host: cdn.modrinth.com\r\n\r\n".as_slice()),
    );
    assert_eq!(
        read_download_fixture_request(&mut request).unwrap(),
        b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n"
    );
}

#[test]
fn download_fixture_request_rejects_eof_before_the_header_terminator() {
    let mut request =
        std::io::Cursor::new(b"GET /retry.jar HTTP/1.1\r\nHost: partial".as_slice());
    assert_eq!(
        read_download_fixture_request(&mut request)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn resource_types_and_download_hosts_reject_unsafe_targets() {
    assert!(ResourceKind::parse("modpack").is_err());
    for url in [
        "http://cdn.modrinth.com/file.jar",
        "https://cdn.modrinth.com.evil.example/file.jar",
        "https://cdn.modrinth.com:444/file.jar",
        "https://user@cdn.modrinth.com/file.jar",
        "file:///C:/example.jar",
    ] {
        assert!(cdn_url(url).is_err(), "{url}");
    }
    assert!(cdn_url("https://cdn.modrinth.com/data/test/versions/test/file.jar").is_ok());
    for value in ["../escape", "project/id", "foo?query=1", "foo%2fbar"] {
        assert!(identifier(value).is_err());
    }
}

#[test]
fn neoforge_metadata_and_maven_coordinates_are_not_misidentified() {
    assert_eq!(
        detect_loader(&serde_json::json!({
            "libraries": [{"name": "net.neoforged:forge:1.20.1-47.1.106:client"}],
            "launcherMetadata": {"loader": "neoforge"}
        })),
        Some("neoforge")
    );
    assert_eq!(
        detect_loader(&serde_json::json!({
            "libraries": [{"name": "net.neoforged.fancymodloader:loader:4.0.45"}]
        })),
        Some("neoforge")
    );
    assert_eq!(
        detect_loader(&serde_json::json!({
            "libraries": [{"name": "net.minecraftforge:fmlcore:1.20.1-47.4.28"}]
        })),
        Some("forge")
    );
}

#[test]
fn optifine_edition_comes_from_the_coordinate() {
    let profile = serde_json::json!({"libraries": [{"name": "optifine:OptiFine:1.12.2_HD_U_G5"}]});
    assert_eq!(loader_version(&profile, "optifine"), Some("HD_U_G5"));
}

#[test]
fn inherited_fabric_versions_resolve_the_vanilla_target_and_reject_cycles() {
    let test_parent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("resource-tests");
    let root = test_parent.join(format!("launcher-resource-test-{}", uuid::Uuid::new_v4()));
    for (id, json) in [
        (
            "fabric-test",
            serde_json::json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.0"}]}),
        ),
        (
            "1.21.1",
            serde_json::json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main"}),
        ),
    ] {
        let dir = root.join("versions").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), json.to_string()).unwrap();
    }
    assert_eq!(
        version_context(&root, "fabric-test").unwrap(),
        ("1.21.1".into(), Some("fabric".into()))
    );
    fs::write(
        root.join("versions/1.21.1/1.21.1.json"),
        r#"{"inheritsFrom":"fabric-test"}"#,
    )
    .unwrap();
    assert!(version_context(&root, "fabric-test")
        .unwrap_err()
        .contains("循环"));
    // The unique absolute test directory is verified before recursive cleanup.
    assert!(
        root.is_absolute()
            && root.starts_with(&test_parent)
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("launcher-resource-test-")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resource_context_uses_verified_vanilla_metadata_when_an_official_folder_was_replaced() {
    use sha1::Digest as _;
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let game = holder.path().join("game");
    let data = holder.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let official = serde_json::to_vec(&serde_json::json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
    })).unwrap();
    let manifest = serde_json::json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{
            "id": "1.21.1", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
            "sha1": format!("{:x}", sha1::Sha1::digest(&official)),
        }]
    });
    fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    let verified = data.join("verified-profiles/versions/1.21.1/1.21.1.json");
    fs::create_dir_all(verified.parent().unwrap()).unwrap();
    fs::write(&verified, &official).unwrap();
    let version = game.join("versions/1.21.1");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("1.21.1.json"), serde_json::json!({
        "id": "1.21.1", "type": "custom", "clientVersion": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}],
        "arguments": {"game": ["--username", "${auth_player_name}"]}
    }).to_string()).unwrap();
    let state = LauncherState::test_fixture(
        data,
        Persisted {
            config: crate::models::Config {
                game_directory: game.to_string_lossy().into_owned(),
                ..crate::models::Config::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let context = resource_context(&state, "1.21.1", None).unwrap();
    assert_eq!(context.game_version, "1.21.1");
    assert_eq!(context.loader, None);
}

#[test]
fn modrinth_details_preserve_real_fields_and_unknown_dependency_types() {
    let details = modrinth_details(
        Project {
            id: "sodium".into(),
            title: "Sodium".into(),
            project_type: "mod".into(),
            slug: Some("sodium".into()),
            description: Some("Rendering".into()),
            icon_url: Some("icon.png".into()),
            downloads: Some(100),
            author: Some("Author".into()),
            external_url: None,
        },
        vec![Version {
            id: "v1".into(),
            version_type: "release".into(),
            name: "1.0".into(),
            version_number: "1.0".into(),
            project_id: "sodium".into(),
            date_published: "2026-01-01".into(),
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            dependencies: vec![
                Dependency {
                    dependency_type: "required".into(),
                    project_id: Some("dep".into()),
                    version_id: None,
                    file_name: Some("dep.jar".into()),
                },
                Dependency {
                    dependency_type: "other".into(),
                    project_id: Some("unknown-dep".into()),
                    version_id: None,
                    file_name: None,
                },
            ],
            environment: String::new(),
            files: vec![],
        }],
        Some(&ResourceContext {
            game_version: "1.21.1".into(),
            loader: Some("fabric".into()),
        }),
    );
    assert_eq!(details.project.downloads, 100);
    assert_eq!(details.project.versions, ["1.21.1"]);
    assert!(details.versions.iter().all(|version| version.compatible));
    assert_eq!(details.dependencies[0].kind, "required");
    assert_eq!(details.dependencies[1].kind, "unknown");
}

// ---- C7: one request path, test endpoints and resource retry -------------

/// Points this thread's Modrinth and CurseForge clients at loopback servers,
/// with no proxy (a system proxy on the test machine cannot reach them).
struct Endpoints;

impl Endpoints {
    fn set(state: &LauncherState, api: &RangeServer, cdn: &RangeServer) -> Self {
        state.update(|persisted| {
            persisted.config.proxy_mode = "none".into();
            Ok(())
        }).unwrap();
        TEST_ENDPOINTS.with(|endpoints| {
            *endpoints.borrow_mut() = Some(TestEndpoints {
                modrinth_api: format!("http://{}", api.address),
                curseforge_api: format!("http://{}", api.address),
                cdn: cdn.address.parse().unwrap(),
                prepared_version: None,
            })
        });
        Endpoints
    }

    /// Stands in for the Minecraft and loader install of a create request.
    fn preparing(self, version_id: &str) -> Self {
        TEST_ENDPOINTS.with(|endpoints| {
            if let Some(endpoints) = endpoints.borrow_mut().as_mut() {
                endpoints.prepared_version = Some(version_id.into());
            }
        });
        self
    }
}

impl Drop for Endpoints {
    fn drop(&mut self) {
        TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    }
}

fn port(server: &RangeServer) -> &str {
    server.address.rsplit(':').next().unwrap()
}

fn json(value: serde_json::Value) -> Scripted {
    Scripted::ok(value.to_string().as_bytes(), "\"j\"")
}

fn modrinth_project() -> Scripted {
    json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "mod"}))
}

fn modrinth_version(id: &str, day: u32, cdn: &RangeServer, bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "id": id, "project_id": "fixture-project", "game_versions": ["1.21.1"], "loaders": ["fabric"],
        "version_type": "release", "date_published": format!("2026-01-{day:02}T00:00:00Z"),
        "files": [{"filename": format!("{id}.jar"), "url": format!("http://cdn.modrinth.com:{}/data/{id}.jar", port(cdn)),
            "primary": true, "size": bytes.len(), "hashes": {"sha512": format!("{:x}", sha2::Sha512::digest(bytes))}}],
        "dependencies": []
    })
}

#[test]
fn automatic_updates_require_a_later_publication_instant() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("beta.jar"), b"beta").unwrap();
    let hash = format!("{:x}", Sha512::digest(b"beta"));
    let cdn = RangeServer::new(vec![]);
    let mut current = modrinth_version("beta", 12, &cdn, b"beta");
    current["version_type"] = "beta".into();
    let mut release = modrinth_version("release", 10, &cdn, b"release");
    let runtime = c8_runtime();
    let mut offers = Vec::new();
    for date in [
        "2026-01-10T00:00:00Z", "2026-01-12T02:00:00+02:00",
        "2026-01-12T01:00:00+02:00", "unknown", "2026-01-12T00:00:00.001Z",
    ] {
        release["date_published"] = date.into();
        let api = RangeServer::new(vec![
            json(serde_json::json!({ &hash: current })),
            json(serde_json::json!([current, release])),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, identified, _) = runtime.block_on(resource_transactions::updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
        )).unwrap();
        assert!(identified.contains("beta.jar"));
        offers.push(rows.len());
    }
    drop(state);
    cleanup_fixture(root);
    assert_eq!(offers, [0, 0, 0, 0, 1]);
}

#[test]
fn modrinth_identification_proxy_authentication_stops_the_update_check() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a.jar"), b"fixture").unwrap();
    let cdn = RangeServer::new(Vec::new());
    let mut errors = Vec::new();
    for tunnel in [false, true] {
        let api = RangeServer::new(vec![Scripted::status(407)]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        if tunnel {
            TEST_ENDPOINTS.with(|endpoints| {
                endpoints.borrow_mut().as_mut().unwrap().modrinth_api = "https://fixture.invalid".into();
            });
            state.update(|data| {
                data.config.proxy_mode = "custom".into();
                data.config.proxy_scheme = "http".into();
                data.config.proxy_host = api.address.rsplit_once(':').unwrap().0.into();
                data.config.proxy_port = port(&api).parse().unwrap();
                Ok(())
            }).unwrap();
        }
        let result = c8_runtime().block_on(resource_transactions::updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
        ));
        assert_eq!(api.count(), 1, "tunnel={tunnel}");
        errors.push(result.err());
    }
    drop(state);
    cleanup_fixture(root);
    assert_eq!(errors, vec![Some("proxy.authentication".to_owned()); 2]);
}

#[test]
fn modrinth_identification_and_get_share_server_deadlines_in_both_directions() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("local.jar"), b"local").unwrap();
    let cdn = RangeServer::new(Vec::new());
    let runtime = c8_runtime();
    for (get_first, status) in [(true, 429), (false, 503)] {
        let api = RangeServer::new(vec![
            Scripted::status(status).with_headers(vec![("Retry-After", "60".into())]),
            json(serde_json::json!({})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let client = client(&state, false).unwrap();
        let get = || runtime.block_on(api_json::<serde_json::Value>(&client, "search", &[])).err();
        let identify = || runtime.block_on(resource_transactions::updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
        )).unwrap().2;
        let (first, second) = if get_first { (get(), identify()) } else { (identify(), get()) };
        assert_eq!(api.count(), 1, "GET first = {get_first}");
        assert_eq!(first.as_deref(), Some(MODRINTH_RATE_LIMITED));
        assert_eq!(second.as_deref(), Some(MODRINTH_RATE_LIMITED));
    }
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_later_modrinth_batch_failure_preserves_earlier_matches() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"same known mod in both batches";
    for index in 0..101 {
        fs::write(directory.join(format!("copy-{index}.jar")), bytes).unwrap();
    }
    let cdn = RangeServer::new(vec![]);
    let version = modrinth_version("known", 1, &cdn, bytes);
    let api = RangeServer::new(vec![
        json(serde_json::json!({ format!("{:x}", Sha512::digest(bytes)): version })),
        Scripted::status(503),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (_, identified, error) = c8_runtime().block_on(resource_transactions::updates(
        &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
    )).unwrap();
    assert_eq!(api.count(), 2, "{error:?}");
    assert!(error.as_deref().is_some_and(|error| error.contains("503")), "{error:?}");
    assert_eq!(identified.len(), 101, "all copies of an identified hash belong to Modrinth");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_modrinth_outage_still_leaves_its_unidentified_files_to_curseforge() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"curseforge only while modrinth is down".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let runtime = c8_runtime();

    // Identification itself fails: nothing is Modrinth's, so CurseForge checks every file.
    let api = RangeServer::new(vec![Scripted::status(503)]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, identified, modrinth_error) = runtime
        .block_on(resource_transactions::updates(&state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod))
        .expect("a Modrinth outage is not a failed check");
    assert!(rows.is_empty() && identified.is_empty());
    assert!(modrinth_error.as_deref().is_some_and(|error| error.contains("503")), "{modrinth_error:?}");
    drop(endpoints);

    let current = c8_fingerprint_of(curseforge_file(1300, "a.jar", 1, &cdn, bytes), bytes);
    let mut current_page = current.clone();
    current_page["releaseType"] = serde_json::json!(1);
    let mut newest = curseforge_file(1301, "a-new.jar", 2, &cdn, b"newer curseforge only file".as_slice());
    newest["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": [current_page, newest]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, _, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &identified,
        ))
        .unwrap();
    assert_eq!(rows.iter().map(|row| row.new_file_id).collect::<Vec<_>>(), [Some(1301)]);
    drop(endpoints);

    // A project's versions fail after identification: its file stays Modrinth's.
    let version = modrinth_version("identified-before-outage", 1, &cdn, bytes);
    let api = RangeServer::new(vec![
        json(serde_json::json!({ format!("{:x}", Sha512::digest(bytes)): version })),
        Scripted::status(500),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, identified, modrinth_error) = runtime
        .block_on(resource_transactions::updates(&state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod))
        .expect("a Modrinth outage is not a failed check");
    assert!(rows.is_empty());
    assert_eq!(identified, HashSet::from(["a.jar".to_owned()]));
    assert!(modrinth_error.as_deref().is_some_and(|error| error.contains("500")), "{modrinth_error:?}");
    drop(endpoints);

    // A cancel still ends the whole check.
    let api = RangeServer::new(vec![Scripted::status(503)]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.begin("resource-check", "fixture", "检查资源更新").unwrap();
    state.control.cancel(&task);
    let result = runtime.block_on(resource_transactions::updates(
        &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
    ));
    assert_eq!(result.map(|_| ()).unwrap_err(), CANCELLED);
    state.control.finish(&task, Some(CANCELLED));
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn aurora_no_success_leaves_no_update_in_the_history() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let updates = ["Aurora.jar", "Sky.jar"].into_iter().map(|file| serde_json::from_value(serde_json::json!({
        "fileName": file, "resourceType": "mod", "newVersionId": "", "source": "modrinth",
    })).unwrap()).collect();
    let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
        &state, "fabric-test".into(), None, updates,
    )).unwrap();
    assert_eq!(result.failed, [0, 1]);
    assert!(result.failure.is_some());
    assert!(resource_transactions::history(&directory).unwrap().is_empty());
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn aurora_one_update_selection_keeps_only_successes_and_undoes_them_together() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("Aurora.jar"), b"first").unwrap();
    fs::write(directory.join("Night.jar.disabled"), b"second").unwrap();
    fs::write(directory.join("Sky.jar"), b"unchanged").unwrap();
    let original = crate::file_inventory::collect_files(&directory).unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"bright", "\"a\""), Scripted::ok(b"dark", "\"b\"")]);
    let version = |name: &str, project: &str, day, bytes: &[u8]| {
        let mut value = modrinth_version(name, day, &cdn, bytes);
        value["project_id"] = project.into();
        value["name"] = project.into();
        value
    };
    let local = json(serde_json::json!({
        format!("{:x}", Sha512::digest(b"first")): version("a", "Aurora", 1, b"first"),
        format!("{:x}", Sha512::digest(b"second")): version("b", "Night", 1, b"second"),
        format!("{:x}", Sha512::digest(b"bright")): version("bright", "Aurora", 2, b"bright"),
    }));
    let api = RangeServer::new(vec![
        local.clone(), json(version("bright", "Aurora", 2, b"bright")),
        local.clone(), local, json(version("dark", "Night", 2, b"dark")),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let during = state.clone();
    crate::test_points::hook(directory.parent().unwrap(), "batch-publication", move || {
        let task = during.control.list().into_iter().find(|job| job.kind == "resource-update").unwrap();
        during.control.set_paused(&task.id, true);
        during.control.cancel(&task.id);
    });
    let requests = [("Aurora.jar", "bright"), ("Sky.jar", "unknown"), ("Night.jar.disabled", "dark")];
    let updates = requests.iter().map(|(file, id)| serde_json::from_value(serde_json::json!({
        "fileName": file, "resourceType": "mod", "newVersionId": id, "source": "modrinth",
    })).unwrap()).collect();
    let failures = runtime.block_on(crate::resource_updates::update_resources_for_state(
        &state, "fabric-test".into(), None, updates,
    )).unwrap().failed;
    assert_eq!(failures, [1]);
    let task = state.control.list().into_iter().find(|job| job.kind == "resource-update").unwrap();
    assert_eq!(task.target, "batch:3:1");
    assert_eq!(task.status, "failed");
    assert_eq!(fs::read(directory.join("bright.jar")).unwrap(), b"bright");
    assert_eq!(fs::read(directory.join("dark.jar.disabled")).unwrap(), b"dark");
    assert_eq!(fs::read(directory.join("Sky.jar")).unwrap(), b"unchanged");
    let rows = resource_transactions::history(&directory).unwrap();
    assert_eq!(rows.len(), 1, "one selection should make one undoable update");
    let row = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(row["items"][0]["name"], "Aurora");
    assert_eq!(row["items"][1]["name"], "Night");
    assert_eq!(row["items"].as_array().unwrap().len(), 2);
    crate::resource_history::batch::rollback(
        directory.parent().unwrap(), rows[0].update_id.strip_prefix("batch/").unwrap(), None,
    ).unwrap();
    assert_eq!(crate::file_inventory::collect_files(&directory).unwrap(), original);
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

mod batch_staging;

fn aurora_request(file: &str, version: &str) -> crate::resource_updates::UpdateRequest {
    serde_json::from_value(serde_json::json!({
        "fileName": file, "resourceType": "mod", "newVersionId": version, "source": "modrinth",
    })).unwrap()
}

fn aurora_version(id: &str, project: &str, day: u32, cdn: &RangeServer) -> serde_json::Value {
    let mut version = modrinth_version(id, day, cdn, id.as_bytes());
    version["project_id"] = project.into();
    version["name"] = project.into();
    version
}

fn aurora_pin(version: &mut serde_json::Value, id: &str) {
    version["dependencies"] = serde_json::json!([{
        "project_id": "Aurora", "version_id": id, "dependency_type": "required"
    }]);
}

#[test]
fn aurora_cancel_while_staging_discards_earlier_updates() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a1.jar"), b"a1").unwrap();
    fs::write(directory.join("n1.jar"), b"n1").unwrap();
    let before = c8_snapshot(&directory);
    let cdn = RangeServer::new(vec![Scripted::ok(b"a2", "\"a\""), Scripted::silent()]);
    let a2 = aurora_version("a2", "Aurora", 2, &cdn);
    let n2 = aurora_version("n2", "Night", 2, &cdn);
    let local = json(serde_json::json!({
        format!("{:x}", Sha512::digest(b"a1")): aurora_version("a1", "Aurora", 1, &cdn),
        format!("{:x}", Sha512::digest(b"a2")): a2,
        format!("{:x}", Sha512::digest(b"n1")): aurora_version("n1", "Night", 1, &cdn),
    }));
    let api = RangeServer::new(vec![local.clone(), json(a2), local, json(n2)]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let updates = vec![aurora_request("a1.jar", "a2"), aurora_request("n1.jar", "n2")];
    let (result, ()) = c8_runtime().block_on(async {
        let update = crate::resource_updates::update_resources_for_state(&state, "fabric-test".into(), None, updates);
        let cancel = async {
            tokio::time::timeout(Duration::from_secs(60), async {
                while cdn.count() < 2 { tokio::time::sleep(Duration::from_millis(10)).await; }
            }).await.unwrap();
            let job = state.control.list().into_iter().find(|job| job.kind == "resource-update").unwrap();
            state.control.cancel(&job.id);
        };
        futures_util::future::join(update, cancel).await
    });
    let after = c8_snapshot(&directory);
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    assert_eq!(after, before);
    assert_eq!(result.err().unwrap().code, "download.cancelled");
}

#[test]
fn aurora_undo_respects_pins_of_the_version_being_restored() {
    for night_first in [false, true] {
        let (failed, shared) = aurora_pair(night_first, "old-pin", None);
        assert!(failed.is_empty());
        assert_eq!(shared, [!night_first, night_first]);
    }
}

#[test]
fn aurora_undo_respects_old_exclusions_in_either_order() {
    for night_first in [false, true] {
        for relation in ["old-exclusion", "old-project-exclusion"] {
            let (failed, shared) = aurora_pair(night_first, relation, None);
            assert!(failed.is_empty());
            assert_eq!(shared, [!night_first, night_first]);
        }
    }
}

fn aurora_pair(night_first: bool, relation: &str, pin: Option<&str>) -> (Vec<usize>, Vec<bool>) {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a1.jar"), b"a1").unwrap();
    fs::write(directory.join("n1.jar"), b"n1").unwrap();
    let mut order = ["a2", "n2"];
    let mut updates = vec![aurora_request("a1.jar", "a2"), aurora_request("n1.jar", "n2")];
    if night_first {
        order.reverse();
        updates.reverse();
    }
    let cdn = RangeServer::new(order.iter().map(|id| Scripted::ok(id.as_bytes(), "\"a\"")).collect());
    let mut a1 = aurora_version("a1", "Aurora", 1, &cdn);
    let mut a2 = aurora_version("a2", "Aurora", 2, &cdn);
    let n1 = aurora_version("n1", "Night", 1, &cdn);
    let n2 = aurora_version("n2", "Night", 2, &cdn);
    if relation == "old-project-exclusion" {
        a1["dependencies"] = serde_json::json!([{
            "project_id": "Night", "dependency_type": "incompatible"
        }]);
    } else if relation == "old-exclusion" {
        a1["dependencies"] = serde_json::json!([{
            "project_id": "Night", "version_id": "n2", "dependency_type": "incompatible"
        }]);
    } else if relation == "old-pin" {
        a1["dependencies"] = serde_json::json!([{
            "project_id": "Night", "version_id": "n1", "dependency_type": "required"
        }]);
    } else {
        a2["dependencies"] = serde_json::json!([{
            "project_id": "Night", "version_id": pin, "dependency_type": relation
        }]);
    }
    let local = json(serde_json::json!({
        format!("{:x}", Sha512::digest(b"a1")): a1,
        format!("{:x}", Sha512::digest(b"a2")): a2,
        format!("{:x}", Sha512::digest(b"n1")): n1,
        format!("{:x}", Sha512::digest(b"n2")): n2,
    }));
    let mut replies = Vec::new();
    for id in order {
        replies.push(local.clone());
        if id == "a2" {
            replies.push(json(a2.clone()));
            if let Some(pin) = pin {
                replies.push(json(if pin == "n2" { n2.clone() } else { n1.clone() }));
            }
        } else {
            replies.push(json(n2.clone()));
        }
    }
    let api = RangeServer::new(replies);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
        &state, "fabric-test".into(), None, updates,
    )).unwrap();
    let rows = resource_transactions::history(&directory).unwrap();
    let shared = rows[0].items.iter().map(|item| item.shared).collect();
    if relation.starts_with("old-") {
        let game = directory.parent().unwrap();
        let id = rows[0].update_id.strip_prefix("batch/").unwrap();
        assert!(crate::resource_history::batch::rollback(game, id, Some(usize::from(night_first))).is_err());
        crate::resource_history::batch::rollback(game, id, None).unwrap();
        assert_eq!(fs::read(directory.join("a1.jar")).unwrap(), b"a1");
        assert_eq!(fs::read(directory.join("n1.jar")).unwrap(), b"n1");
    }
    if relation == "incompatible" && pin == Some("n1") {
        assert!(crate::resource_history::batch::rollback(
            directory.parent().unwrap(), rows[0].update_id.strip_prefix("batch/").unwrap(), Some(0),
        ).is_err());
    }
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    (result.failed, shared)
}

#[test]
fn aurora_pair_rejects_one_way_conflicts_in_either_order() {
    for first in [true, false] {
        assert_eq!(aurora_pair(first, "incompatible", Some("n2")), (vec![1], vec![false]));
    }
}

#[test]
fn aurora_pair_undo_cannot_restore_an_incompatible_version() {
    assert_eq!(aurora_pair(true, "incompatible", Some("n1")), (vec![], vec![true, false]));
}

#[test]
fn aurora_pair_allows_compatible_unpinned_upgrades_in_either_order() {
    for first in [true, false] {
        let (failed, shared) = aurora_pair(first, "required", None);
        assert!(failed.is_empty());
        assert_eq!(shared.len(), 2);
    }
}

#[test]
fn aurora_review_later_plan_cannot_reverse_an_update_or_its_pinned_requirement() {
    for pin_first in [false, true] {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a1.jar"), b"a1").unwrap();
        fs::write(directory.join("n1.jar"), b"n1").unwrap();
        let downloads = if pin_first { vec!["n2", "a2"] } else { vec!["a2", "a1", "n2"] };
        let cdn = RangeServer::new(downloads.into_iter().map(|id| Scripted::ok(id.as_bytes(), "\"a\"")).collect());
        let a1 = aurora_version("a1", "Aurora", 1, &cdn);
        let a2 = aurora_version("a2", "Aurora", 2, &cdn);
        let n1 = aurora_version("n1", "Night", 1, &cdn);
        let mut n2 = aurora_version("n2", "Night", 2, &cdn);
        aurora_pin(&mut n2, "a1");
        let local = json(serde_json::json!({
            format!("{:x}", Sha512::digest(b"a1")): a1,
            format!("{:x}", Sha512::digest(b"a2")): a2,
            format!("{:x}", Sha512::digest(b"n1")): n1,
            format!("{:x}", Sha512::digest(b"n2")): n2,
        }));
        let mut updates = vec![aurora_request("a1.jar", "a2"), aurora_request("n1.jar", "n2")];
        let api = RangeServer::new(if pin_first {
            updates.reverse();
            vec![local.clone(), json(n2), json(a1), local, json(a2)]
        } else {
            vec![local.clone(), json(a2), local, json(n2), json(a1)]
        });
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
            &state, "fabric-test".into(), None, updates,
        )).unwrap();
        assert_eq!(result.failed, [1], "pin_first={pin_first}, {:?}", result.failure);
        assert_eq!(result.failure.unwrap().code, "resource.planChanged");
        assert_eq!(directory.join("a1.jar").exists(), pin_first);
        assert_eq!(directory.join("a2.jar").exists(), !pin_first);
        assert_eq!(directory.join("n2.jar").exists(), pin_first);
        assert_eq!(resource_transactions::history(&directory).unwrap()[0].items.len(), 1);
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }
}

fn aurora_curseforge_request() -> crate::resource_updates::UpdateRequest {
    serde_json::from_value(serde_json::json!({
        "fileName": "old.jar", "resourceType": "mod", "newVersionId": "1001",
        "source": "curseforge", "newFileId": 1001,
    })).unwrap()
}

#[test]
fn aurora_review_curseforge_consumer_protects_a_modrinth_library_until_undone() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("old.jar"), b"old").unwrap();
    fs::write(directory.join("n1.jar"), b"n1").unwrap();
    let cdn = RangeServer::new(vec![
        Scripted::ok(b"a1", "\"a\""), Scripted::ok(b"n2", "\"n\""), Scripted::ok(b"new", "\"c\""),
    ]);
    let mut n2 = aurora_version("n2", "Night", 2, &cdn);
    aurora_pin(&mut n2, "a1");
    let current = c8_fingerprint_of(curseforge_file(1000, "old.jar", 1, &cdn, b"old"), b"old");
    let new_file = curseforge_dependency_file(1001, 456, "new.jar", 2, &cdn, b"new",
        serde_json::json!([{"modId":789, "relationType":3}]));
    let dependency = curseforge_dependency_file(1002, 789, "lib.jar", 1, &cdn, b"a1", serde_json::json!([]));
    let api = RangeServer::new(vec![
        json(serde_json::json!({
            format!("{:x}", Sha512::digest(b"n1")): aurora_version("n1", "Night", 1, &cdn),
        })), json(n2), json(aurora_version("a1", "Aurora", 1, &cdn)),
        c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file})),
        curseforge_project_for(789, "Aurora"), json(serde_json::json!({"data":[dependency]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
        &state, "fabric-test".into(), None, vec![aurora_request("n1.jar", "n2"), aurora_curseforge_request()],
    )).unwrap();
    assert!(result.failed.is_empty(), "{:?}", result.failure);
    let rows = resource_transactions::history(&directory).unwrap();
    let id = rows[0].update_id.strip_prefix("batch/").unwrap();
    let game = directory.parent().unwrap();
    assert!(crate::resource_history::batch::rollback(game, id, Some(0)).is_err());
    assert_eq!(fs::read(directory.join("a1.jar")).unwrap(), b"a1");
    crate::resource_history::batch::rollback(game, id, Some(1)).unwrap();
    crate::resource_history::batch::rollback(game, id, Some(0)).unwrap();
    assert!(!directory.join("a1.jar").exists());
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[cfg(windows)]
#[test]
fn aurora_review_locked_shader_does_not_stop_independent_curseforge_updates() {
    use std::os::windows::fs::OpenOptionsExt;
    for selected in [false, true] {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("old.jar"), b"old").unwrap();
        let shaders = directory.parent().unwrap().join("shaderpacks");
        fs::create_dir_all(&shaders).unwrap();
        fs::write(shaders.join("Night.zip"), b"night").unwrap();
        let lock = fs::File::options().read(true).share_mode(0).open(shaders.join("Night.zip")).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
        let current = c8_fingerprint_of(curseforge_file(1000, "old.jar", 1, &cdn, b"old"), b"old");
        let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(),
            json(serde_json::json!({"data": curseforge_file(1001, "new.jar", 2, &cdn, b"new")}))]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let mut updates = vec![aurora_curseforge_request()];
        if selected {
            updates.insert(0, serde_json::from_value(serde_json::json!({
                "fileName": "Night.zip", "resourceType": "shader", "newVersionId": "night2"
            })).unwrap());
        }
        let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
            &state, "fabric-test".into(), None, updates,
        )).unwrap();
        assert_eq!(result.failed, if selected { vec![0] } else { vec![] });
        assert_eq!(fs::read(directory.join("new.jar")).unwrap(), b"new");
        drop(lock);
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }
}

#[test]
fn aurora_review_only_the_requested_dependency_version_clears_a_failure() {
    for requested in ["a3", "a2"] {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a1.jar"), b"a1").unwrap();
        fs::write(directory.join("n1.jar"), b"n1").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"a2", "\"a\""), Scripted::ok(b"n2", "\"n\"")]);
        let mut n2 = aurora_version("n2", "Night", 2, &cdn);
        aurora_pin(&mut n2, "a2");
        let api = RangeServer::new(vec![
            json(serde_json::json!({})),
            json(serde_json::json!({
                format!("{:x}", Sha512::digest(b"a1")): aurora_version("a1", "Aurora", 1, &cdn),
                format!("{:x}", Sha512::digest(b"n1")): aurora_version("n1", "Night", 1, &cdn),
            })), json(n2), json(aurora_version("a2", "Aurora", 2, &cdn)),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime().block_on(crate::resource_updates::update_resources_for_state(
            &state, "fabric-test".into(), None, vec![aurora_request("a1.jar", requested), aurora_request("n1.jar", "n2")],
        )).unwrap();
        assert_eq!(fs::read(directory.join("a2.jar")).unwrap(), b"a2");
        assert_eq!(result.failed, if requested == "a3" { vec![0] } else { vec![] });
        if requested == "a2" {
            let rows = resource_transactions::history(&directory).unwrap();
            let names: Vec<_> = rows[0].items.iter().map(|item| item.name.as_str()).collect();
            assert_eq!(names, ["Night", "Aurora"]);
            assert!(rows[0].items.iter().all(|item| item.shared));
        }
        assert_eq!(result.failure.is_some(), requested == "a3");
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }
}

#[test]
fn applying_an_update_rechecks_the_installed_publication_time() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("beta.jar"), b"beta").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"older", "\"o\"")]);
    let local = json(serde_json::json!({
        format!("{:x}", Sha512::digest(b"beta")): modrinth_version("beta", 12, &cdn, b"beta")
    }));
    let api = RangeServer::new(vec![
        local.clone(), json(modrinth_version("release", 10, &cdn, b"older")), local,
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(resource_transactions::update_one(
        &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "beta.jar", "release",
    ));
    let retained = fs::read(directory.join("beta.jar"));
    drop(state);
    cleanup_fixture(root);
    let error = result.err().expect("an older release replaced the installed build");
    assert_eq!(expected(error).code, "resource.notNewer");
    assert_eq!(cdn.count(), 0);
    assert_eq!(retained.unwrap(), b"beta");
}

#[test]
fn modrinth_refuses_unrelated_files_at_download_and_disabled_names() {
    for (enabled, occupied) in [(true, "new.jar"), (false, "new.jar"), (false, "new.jar.disabled")] {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(occupied), b"manual").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
        let api = RangeServer::new(vec![json(serde_json::json!({}))]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let selected = serde_json::from_value(modrinth_version("new", 2, &cdn, b"new")).unwrap();
        let result = c8_runtime().block_on(resource_transactions::install(
            &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
            ResourceKind::Mod, enabled, None,
        ));
        let original = fs::read(directory.join(occupied));
        let committed = journals(&state);
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
        let error = result.err().expect("unrelated file was displaced");
        assert!(error.contains("已存在不同内容的同名文件"), "{error}");
        assert_eq!(original.unwrap(), b"manual");
        assert!(committed.is_empty());
    }
}

#[test]
fn modrinth_disabled_update_reports_only_the_displaced_copy() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("enabled.jar"), b"active").unwrap();
    fs::write(directory.join("old.jar.disabled"), b"old").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
    let mut local = serde_json::Map::new();
    for (name, bytes) in [("enabled", &b"active"[..]), ("old", &b"old"[..])] {
        local.insert(format!("{:x}", Sha512::digest(bytes)), modrinth_version(name, 1, &cdn, bytes));
    }
    let api = RangeServer::new(vec![json(Value::Object(local))]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let selected = serde_json::from_value(modrinth_version("new", 2, &cdn, b"new")).unwrap();
    let installed = c8_runtime().block_on(resource_transactions::install(
        &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
        ResourceKind::Mod, false, None,
    )).unwrap();
    let enabled = fs::read(directory.join("enabled.jar"));
    let disabled = fs::read(directory.join("new.jar.disabled"));
    let replaced = !directory.join("old.jar.disabled").exists();
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    assert_eq!(enabled.unwrap(), b"active");
    assert_eq!(disabled.unwrap(), b"new");
    assert!(replaced);
    let warning = installed.warning.unwrap();
    assert!(warning.contains("old.jar.disabled") && !warning.contains("enabled.jar"));
}

fn modrinth_request(pin: Option<&str>) -> ResourceRequest {
    ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "fixture-project".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(), instance_id: None, file_id: None, resource_version_id: pin.map(str::to_owned),
        },
    }
}

fn mods(state: &LauncherState) -> PathBuf {
    resource_target(state, "fabric-test", None, ResourceKind::Mod).unwrap().directory
}

fn task_row(state: &LauncherState, id: &str) -> crate::downloads::DownloadJob {
    state.control.list().into_iter().find(|job| job.id == id).unwrap()
}

fn journals(state: &LauncherState) -> Vec<String> {
    let history = mods(state).parent().unwrap().join(".launcher-resource-history").join("mods");
    let mut found = Vec::new();
    for entry in fs::read_dir(history).into_iter().flatten().flatten() {
        if let Ok(text) = fs::read_to_string(entry.path().join("journal.json")) {
            found.push(text);
        }
    }
    found
}

fn run(state: &Arc<LauncherState>, task: &str, request: ResourceRequest) -> AppResult<ResourceOutcome> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(run_resource_request(state, None, task, request))
}

#[test]
fn c6_2_the_reserved_modrinth_version_is_the_file_written() {
    let (root, state) = resource_fixture();
    let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
    let cdn = RangeServer::new(vec![Scripted::ok(older, "\"o\"")]);
    // The pinned version is fetched by id; the newer one is never asked for.
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, older))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = modrinth_request(Some("older"));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "older.jar");
    assert_eq!(fs::read(mods(&state).join("older.jar")).unwrap(), older);
    assert!(!mods(&state).join("newer.jar").exists());
    assert_eq!(api.header(0, ":path").as_deref(), Some("/project/fixture-project"));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/version/older"));
    assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/data/older.jar")));
    let journals = journals(&state);
    assert_eq!(journals.len(), 1);
    assert!(journals[0].contains("older.jar") && !journals[0].contains("newer"), "{}", journals[0]);
    assert_eq!(task_row(&state, &task).status, "completed");
    let _ = newer;
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c6_2_a_version_response_for_another_id_writes_nothing() {
    let (root, state) = resource_fixture();
    let bytes = b"newer mod".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"n\"")]);
    // Asked for "older", the service answers with "newer".
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, bytes))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = modrinth_request(Some("older"));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
    assert_eq!(cdn.count(), 0);
    assert!(!mods(&state).exists(), "no resource file");
    assert!(journals(&state).is_empty(), "no transaction");
    assert_eq!(task_row(&state, &task).status, "failed");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn cancelling_modrinth_identification_stops_later_batches() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    for index in 0..201 {
        fs::write(directory.join(format!("{index}.jar")), index.to_string()).unwrap();
    }
    let cdn = RangeServer::new(Vec::new());
    let empty = json(serde_json::json!({}));
    let api = RangeServer::new(vec![
        modrinth_project(), json(modrinth_version("new", 2, &cdn, b"new")),
        empty.clone().delayed(Duration::from_secs(1)), empty.clone(), empty,
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = modrinth_request(Some("new"));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let (result, ()) = c8_runtime().block_on(async {
        let install = run_resource_request(&state, None, &task, request);
        let cancel = async {
            tokio::time::timeout(Duration::from_secs(30), async {
                while api.count() < 3 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
            state.control.cancel(&task);
        };
        futures_util::future::join(install, cancel).await
    });
    assert_eq!(result.err().unwrap().code, "download.cancelled");
    assert_eq!(api.header(2, ":path").as_deref(), Some("/version_files"));
    assert_eq!(api.count(), 3, "no later identification requests after cancellation");
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_cancel_drops_a_stalled_modrinth_lookup_of_an_install_at_once() {
    let (root, state) = resource_fixture();
    let cdn = RangeServer::new(Vec::new());
    let runtime = c8_runtime();
    // The install stalls at each lookup in turn: (answers, requests seen at the cancel).
    for (label, script, stalled_at) in [
        ("the project request", vec![Scripted::silent()], 1),
        ("the version request", vec![modrinth_project(), Scripted::silent()], 2),
        (
            "a late project answer",
            vec![modrinth_project().delayed(Duration::from_secs(1)), Scripted::silent()],
            1,
        ),
    ] {
        let api = RangeServer::new(script);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(Some("older"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let (result, cancelled) = runtime.block_on(async {
            let install = run_resource_request(&state, None, &task, request);
            let cancel = async {
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while api.count() < stalled_at && std::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                state.control.cancel(&task);
                std::time::Instant::now()
            };
            futures_util::future::join(install, cancel).await
        });
        let elapsed = cancelled.elapsed();
        let error = result.err().unwrap_or_else(|| panic!("{label}: installed after the cancel"));
        assert_eq!(error.code, "download.cancelled", "{label}: {error:?}");
        assert!(elapsed < Duration::from_secs(2), "{label}: the cancel waited {elapsed:?}");
        // Give a late answer time to arrive: no further lookup follows it.
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(api.count(), stalled_at, "{label}: nothing is sent after the cancel");
        assert_eq!(task_row(&state, &task).status, "cancelled", "{label}");
        assert!(state.control.is_idle(), "{label}");
        drop(endpoints);
    }
    assert!(!mods(&state).exists(), "no resource file");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c6_2_the_reserved_curseforge_file_is_the_file_written() {
    let (root, state) = resource_fixture();
    // A synthetic key of the right shape, assembled here.
    let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
    crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
    let bytes = b"pinned curseforge mod".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
    let file = serde_json::json!({"data": {
        "id": 123, "modId": 456, "gameId": 432, "isAvailable": true, "fileName": "pinned.jar",
        "fileLength": bytes.len(), "downloadUrl": format!("http://edge.forgecdn.net:{}/files/pinned.jar", port(&cdn)),
        "hashes": [{"algo": 1, "value": format!("{:x}", sha1::Sha1::digest(bytes))}, {"algo": 2, "value": format!("{:x}", md5::compute(bytes))}],
        "gameVersions": ["1.21.1", "Fabric"], "dependencies": []
    }});
    let project = serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    }});
    let api = RangeServer::new(vec![json(project), json(file)]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(123), resource_version_id: None },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "pinned.jar");
    assert_eq!(fs::read(mods(&state).join("pinned.jar")).unwrap(), bytes);
    assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/456"));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/123"));
    assert!(api.header(1, "x-api-key").is_some_and(|value| value == key), "the saved key is sent");
    assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/files/pinned.jar")));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn u0256_a_resource_retry_installs_the_version_the_first_run_chose() {
    let (root, state) = resource_fixture();
    let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
    // First run: "latest" resolves to "newer", then the CDN refuses the file.
    let cdn = RangeServer::new(vec![Scripted::status(404)]);
    let api = RangeServer::new(vec![
        modrinth_project(),
        json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = modrinth_request(None);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    assert!(run(&state, &task, request).is_err());
    assert!(api.header(1, ":path").unwrap().starts_with("/project/fixture-project/version"));
    let row = task_row(&state, &task);
    assert_eq!((row.status.as_str(), row.retryable), ("failed", true));
    let pinned = modrinth_request(Some("newer"));
    assert_eq!(row.retry_request(), Some(crate::downloads::RetryRequest::Resource { request: pinned.clone() }));
    drop((endpoints, api, cdn));

    // The retry is a reserved task claimed with that exact request, and asks for "newer" by id.
    let (retried, planned) = state.control.queue_retry(&task).unwrap();
    assert_eq!(planned, crate::downloads::RetryRequest::Resource { request: pinned.clone() });
    let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, newer))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    assert!(run(&state, &retried, modrinth_request(None)).is_err(), "the claim needs the identical request");
    let installed = run(&state, &retried, pinned).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "newer.jar");
    assert_eq!(api.header(1, ":path").as_deref(), Some("/version/newer"));
    assert_eq!(fs::read(mods(&state).join("newer.jar")).unwrap(), newer);
    let row = task_row(&state, &retried);
    assert_eq!((row.status.as_str(), row.retried_from.as_deref()), ("completed", Some(task.as_str())));
    assert!(!task_row(&state, &task).retryable, "the first row is not retried twice");
    drop(state);
    cleanup_fixture(root);
}

fn create_request(source: ResourceSource, kind: &str, file_id: Option<u64>, pin: Option<&str>) -> ResourceRequest {
    ResourceRequest {
        source,
        project_id: if source == ResourceSource::Curseforge { "456".into() } else { "fixture-project".into() },
        resource_type: kind.into(),
        target: ReservedTarget::Create {
            game_version: "1.21.1".into(), loader: "fabric".into(), loader_version: None,
            name: "Fixture".into(), file_id, resource_version_id: pin.map(str::to_owned),
        },
    }
}

#[test]
fn resource_create_validates_the_real_folder_before_reservation() {
    for name in ["Pack: Lite".into(), "a".repeat(65), "Pack;Old".into()] {
        let mut request = create_request(ResourceSource::Modrinth, "mod", None, None);
        let ReservedTarget::Create { name: value, .. } = &mut request.target else { unreachable!() };
        *value = name.clone();
        assert_eq!(validate_resource_request(&request).unwrap_err().code,
            crate::errors::INSTANCE_FOLDER_NAME_INVALID, "{name}");
    }
}

#[test]
fn resource_create_refuses_an_occupied_folder_before_lookup() {
    let (root, state) = resource_fixture();
    let api = RangeServer::new(vec![Scripted::status(400)]);
    let _endpoints = Endpoints::set(&state, &api, &api);
    let mut request = create_request(ResourceSource::Modrinth, "mod", None, None);
    let ReservedTarget::Create { name, .. } = &mut request.target else { unreachable!() };
    *name = "Fabric-Test".into();
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    drop(state);
    cleanup_fixture(root);
    assert_eq!(error.code, crate::errors::INSTANCE_FOLDER_NAME_TAKEN);
    assert_eq!(api.count(), 0);
}

fn save_curseforge_key(state: &LauncherState) -> String {
    // A synthetic key of the right shape, assembled here.
    let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
    crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
    key
}

fn curseforge_project() -> Scripted {
    json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    }}))
}

fn curseforge_file(id: u64, name: &str, day: u32, cdn: &RangeServer, bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "id": id, "modId": 456, "gameId": 432, "isAvailable": true, "fileName": name,
        "fileLength": bytes.len(), "downloadUrl": format!("http://edge.forgecdn.net:{}/files/{name}", port(cdn)),
        "hashes": [{"algo": 1, "value": format!("{:x}", sha1::Sha1::digest(bytes))}, {"algo": 2, "value": format!("{:x}", md5::compute(bytes))}],
        "gameVersions": ["1.21.1", "Fabric"], "dependencies": [], "fileDate": format!("2026-01-{day:02}T00:00:00Z")
    })
}

fn curseforge_project_for(id: u64, name: &str) -> Scripted {
    json(serde_json::json!({"data": {
        "id": id, "gameId": 432, "name": name, "slug": format!("fixture-{id}"),
        "summary": name, "classId": 6, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}))
}

fn curseforge_dependency_file(
    id: u64,
    mod_id: u64,
    name: &str,
    day: u32,
    cdn: &RangeServer,
    bytes: &[u8],
    dependencies: serde_json::Value,
) -> serde_json::Value {
    let mut file = curseforge_file(id, name, day, cdn, bytes);
    file["modId"] = serde_json::json!(mod_id);
    file["releaseType"] = serde_json::json!(1);
    file["dependencies"] = dependencies;
    file
}

fn curseforge_dependency(mod_id: u64, relation_type: u32) -> serde_json::Value {
    serde_json::json!({"modId": mod_id, "relationType": relation_type})
}

fn curseforge_existing_request(project_id: &str, file_id: Option<u64>) -> ResourceRequest {
    ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: project_id.into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id,
            resource_version_id: None,
        },
    }
}

fn curseforge_fingerprint_answer(mod_id: u64, file: serde_json::Value) -> Scripted {
    json(serde_json::json!({
        "data": {"exactMatches": [{"id": mod_id, "file": file}]}
    }))
}

fn instance_mods(state: &LauncherState, instance_id: &str) -> PathBuf {
    let data = state.snapshot().unwrap();
    let version_id = data
        .instances
        .iter()
        .find(|instance| instance.id == instance_id)
        .map(|instance| instance.version_id.clone())
        .unwrap_or_else(|| "fabric-test".into());
    resource_target(state, &version_id, Some(instance_id), ResourceKind::Mod).unwrap().directory
}

#[test]
fn a_resource_create_hides_only_the_loader_folder_its_own_install_created() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let named = |source: ResourceSource, name: &str| {
        let mut request = if source == ResourceSource::Modrinth {
            create_request(source, "mod", None, Some("older"))
        } else {
            create_request(source, "mod", Some(123), None)
        };
        if let ReservedTarget::Create { name: target, .. } = &mut request.target {
            *target = name.into();
        }
        request
    };
    let bytes = b"created mod".as_slice();
    for (source, loader_folder) in [(ResourceSource::Modrinth, "fabric-new"), (ResourceSource::Curseforge, "fabric-newer")] {
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"m\"")]);
        let api = if source == ResourceSource::Modrinth {
            RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, bytes))])
        } else {
            RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))])
        };
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing(loader_folder);
        // The stand-in install creates its loader folder, as the real one would.
        let game = root.clone();
        let folder = loader_folder.to_owned();
        PREPARED_INSTALL.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                let directory = game.join("versions").join(&folder);
                fs::create_dir_all(&directory).unwrap();
                fs::write(
                    directory.join(format!("{folder}.json")),
                    serde_json::json!({
                        "id": folder, "inheritsFrom": "1.21.1",
                        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }],
                        "launcherMetadata": { "loaderVersion": "0.16.9" }
                    })
                    .to_string(),
                )
                .unwrap();
            }))
        });
        let request = named(source, &format!("New {loader_folder}"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let created = run(&state, &task, request).unwrap().created().unwrap();
        assert_eq!(created.instance.derived_from.as_deref(), Some(loader_folder), "{source:?}");
        drop((_endpoints, api, cdn));

        // A create that reuses a loader folder already on disk hides nothing.
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"m\"")]);
        let api = if source == ResourceSource::Modrinth {
            RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, bytes))])
        } else {
            RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))])
        };
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = named(source, &format!("Reused {loader_folder}"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let reused = run(&state, &task, request).unwrap().created().unwrap();
        assert_eq!(reused.instance.derived_from, None, "{source:?}");
    }
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let mut visible: Vec<String> = crate::instance_records::visible_instances(&state.snapshot().unwrap())
        .into_iter()
        .map(|instance| instance.version_id)
        .collect();
    visible.sort();
    assert_eq!(
        visible,
        ["1.21.1", "New fabric-new", "New fabric-newer", "Reused fabric-new", "Reused fabric-newer", "fabric-test"],
        "only the loader folders the creates installed are hidden"
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c6_2_a_modrinth_create_writes_the_reserved_version_into_its_new_instance() {
    let (root, state) = resource_fixture();
    let older = b"older mod".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(older, "\"o\"")]);
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, older))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let request = create_request(ResourceSource::Modrinth, "mod", None, Some("older"));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let created = run(&state, &task, request).unwrap().created().unwrap();
    assert_eq!(fs::read(instance_mods(&state, &created.instance.id).join("older.jar")).unwrap(), older);
    assert_eq!(api.header(0, ":path").as_deref(), Some("/project/fixture-project"));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/version/older"));
    assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/data/older.jar")));
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c6_2_a_curseforge_create_writes_the_reserved_file_and_refuses_another() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let bytes = b"pinned curseforge mod".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
    let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))]);
    let endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let request = create_request(ResourceSource::Curseforge, "mod", Some(123), None);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let created = run(&state, &task, request.clone()).unwrap().created().unwrap();
    assert_eq!(fs::read(instance_mods(&state, &created.instance.id).join("pinned.jar")).unwrap(), bytes);
    assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/456"));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/123"));
    assert_eq!(cdn.count(), 1);
    drop((endpoints, api, cdn));

    // Asked for file 123, the service answers with file 124: no instance, no download.
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
    let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(124, "other.jar", 1, &cdn, bytes)}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let task = state.control.reserve_resource(request.clone()).unwrap();
    assert!(run(&state, &task, request).is_err());
    assert_eq!((cdn.count(), state.snapshot().unwrap().instances.len()), (0, 1));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_create_installs_required_dependencies_in_one_transaction() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"create main mod".as_slice();
    let dep_bytes = b"create required dependency".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(dep_bytes, "\"d\""),
    ]);
    let mut main = curseforge_file(28001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let dep = curseforge_dependency_file(
        28002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let request = create_request(ResourceSource::Curseforge, "mod", Some(28001), None);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let created = run(&state, &task, request).unwrap().created().unwrap();
    let directory = instance_mods(&state, &created.instance.id);
    assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    assert_eq!(cdn.count(), 2);
    let history = resource_transactions::history(&directory).unwrap();
    assert_eq!(history.len(), 1, "one transaction holds both files");
    assert_eq!(
        history[0].projects,
        ["cf:456".to_owned(), "cf:789".to_owned()]
    );
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_create_refuses_a_restricted_dependency_before_the_instance_exists() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"restricted create main".as_slice();
    let dep_bytes = b"restricted create dependency".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(28101, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let mut dep = curseforge_dependency_file(
        28102,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    dep.as_object_mut().unwrap().remove("downloadUrl");
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Restricted Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let request = create_request(ResourceSource::Curseforge, "mod", Some(28101), None);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
    assert_eq!(error.params["name"], "Restricted Dependency");
    assert_eq!(error.params["file"], "dependency.jar");
    assert_eq!(error.params["folder"], "mods");
    assert_eq!(
        error.params["url"],
        "https://www.curseforge.com/projects/789"
    );
    assert!(state.snapshot().unwrap().instances.is_empty());
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c6_2_a_curseforge_file_response_for_another_id_writes_nothing() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let bytes = b"other curseforge mod".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"o\"")]);
    // Asked for file 123, the service answers with file 124.
    let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(124, "other.jar", 1, &cdn, bytes)}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(123), resource_version_id: None },
        ..create_request(ResourceSource::Curseforge, "mod", None, None)
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.detail.as_deref(), Some("CurseForge 文件不属于所选项目"));
    assert_eq!(cdn.count(), 0);
    assert!(!mods(&state).exists());
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn u0256_a_curseforge_retry_installs_the_file_the_first_run_chose() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let (newer, older) = (b"newer curseforge mod".as_slice(), b"older curseforge mod".as_slice());
    let cdn = RangeServer::new(vec![Scripted::status(404)]);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": [curseforge_file(5000, "older.jar", 1, &cdn, older), curseforge_file(5001, "newer.jar", 2, &cdn, newer)]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let latest = ResourceRequest {
        target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: None, resource_version_id: None },
        ..create_request(ResourceSource::Curseforge, "mod", None, None)
    };
    let task = state.control.reserve_resource(latest.clone()).unwrap();
    assert!(run(&state, &task, latest.clone()).is_err());
    assert!(api.header(1, ":path").unwrap().starts_with("/mods/456/files?"));
    let pinned = ResourceRequest {
        target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(5001), resource_version_id: None },
        ..latest
    };
    let row = task_row(&state, &task);
    assert_eq!((row.retryable, row.retry_request()), (true, Some(crate::downloads::RetryRequest::Resource { request: pinned.clone() })));
    drop((endpoints, api, cdn));

    let (retried, _) = state.control.queue_retry(&task).unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
    let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(5001, "newer.jar", 2, &cdn, newer)}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    run(&state, &retried, pinned).unwrap();
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/5001"));
    assert_eq!(fs::read(mods(&state).join("newer.jar")).unwrap(), newer);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn aurora_retry_refuses_a_recreated_registration() {
    aurora_changed_target("promote");
}

#[test]
fn aurora_retry_refuses_a_replacement_from_create() {
    aurora_changed_target("create");
}

#[test]
fn aurora_retry_leaves_redirected_deletions_alone() {
    aurora_changed_target("redirect");
}

fn aurora_changed_target(change: &str) {
    let (root, state) = resource_fixture();
    let cdn = RangeServer::new(vec![Scripted::status(404), Scripted::ok(b"newer", "\"n\"")]);
    let version = modrinth_version("newer", 2, &cdn, b"newer");
    let api = RangeServer::new(vec![
        modrinth_project(), json(serde_json::json!([version])),
        modrinth_project(), json(version),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let create = create_request(ResourceSource::Modrinth, "mod", None, None);
    let task = state.control.reserve_resource(create.clone()).unwrap();
    assert_eq!(run(&state, &task, create).err().unwrap().code, "resource.installAfterCreate");
    let (retry, crate::downloads::RetryRequest::Resource { request }) =
        state.control.queue_retry(&task).unwrap() else { panic!("expected resource retry") };
    if change == "redirect" {
        state.update(|data| {
            let instance = &mut data.instances[0];
            instance.isolated = false;
            instance.game_directory = data.config.game_directory.clone();
            Ok(())
        }).unwrap();
        interrupted_delete_stage(&root.join("mods"));
    } else {
        let original = state.snapshot().unwrap().instances.remove(0);
        fs::rename(&original.game_directory, root.join("Aurora-away")).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let name = Some(original.version_id.clone());
        let replacement = if change == "create" {
            tokio::runtime::Runtime::new().unwrap().block_on(crate::instance_creation::create_game_instance_with(
                &state, name, "1.21.1".into(), "fabric".into(),
                async { Ok(("1.21.1".into(), "fabric-test".into(), "0.16.9".into())) },
            )).unwrap()
        } else {
            crate::instance_creation::create_instance_from_version_inner(&state, name, "fabric-test".into()).unwrap()
        };
        assert_eq!(replacement.id, original.id);
        assert_eq!(replacement.game_directory, original.game_directory);
    }
    let result = run(&state, &retry, request);
    assert!(!root.join("mods/A.jar").exists(), "must not recover a redirected deletion");
    let row = task_row(&state, &retry);
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
    assert_eq!(api.count(), 2, "changed target must be rejected before lookup");
    assert_eq!(result.err().unwrap().code, "download.retryUnsupported");
    assert!(!row.retryable);
}

// Stop after the instance state is on disk, while the journal still says Create.
fn interrupt_after_registration<T>(state: &LauncherState, install: impl FnOnce() -> T) {
    crate::test_points::hook(&state.data_dir, "resource-registered", || panic!("after registration"));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(install));
    assert_eq!(stopped.err().unwrap().downcast_ref::<&str>(), Some(&"after registration"));
}

#[test]
fn registered_create_keeps_the_retained_id_and_curseforge_file() {
    use crate::downloads::RetryRequest;
    let (root, fixture) = resource_fixture();
    fixture.update(|data| {
        data.instances.push(Instance {
            id: "retained".into(), version_id: "Fixture".into(), kind: "version".into(),
            game_folder: data.config.game_directory.clone(), game_directory: data.config.game_directory.clone(),
            hidden: true, created_at: "2025-01-02T00:00:00Z".into(),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    drop(fixture);
    let state = LauncherState::load_from(root.clone()).unwrap();
    let request = create_request(ResourceSource::Curseforge, "mod", Some(123), None);
    let task = state.control.begin_recorded("resource", "456", "Install", None,
        RetryRequest::Resource { request: request.clone() }).unwrap();
    interrupt_after_registration(&state, || tauri::async_runtime::block_on(create_resource_instance_then_install(
        &state, &task, "Fixture".into(), "fabric-test".into(), None,
        |_| async { panic!("install must not start") },
    )));
    let instance = state.snapshot().unwrap().instances.remove(0);
    assert_eq!(instance.id, "retained");
    assert!(!instance.hidden && instance.isolated);
    drop(state);
    let state = LauncherState::load_from(root.clone()).unwrap();
    let retry = state.control.queue_retry(&task);
    drop(state);
    cleanup_fixture(root);
    assert_eq!(retry.unwrap().1, RetryRequest::Resource { request: crate::resource_paths::into_instance(request, &instance) });
}

fn interrupt_registered_create() -> (PathBuf, Arc<LauncherState>, String, String) {
    let (root, fixture) = resource_fixture();
    fixture.save().unwrap();
    drop(fixture);
    let state = Arc::new(LauncherState::load_from(root.clone()).unwrap());
    let cdn = RangeServer::new(vec![]);
    let version = modrinth_version("chosen", 2, &cdn, b"chosen");
    let api = RangeServer::new(vec![modrinth_project(), json(serde_json::json!([version]))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let create = create_request(ResourceSource::Modrinth, "mod", None, None);
    let task = state.control.reserve_resource(create.clone()).unwrap();
    let pinned = create_request(ResourceSource::Modrinth, "mod", None, Some("chosen"));
    let other = state.control.reserve_resource(pinned.clone()).unwrap();
    interrupt_after_registration(&state, || run(&state, &task, create));
    assert_eq!(cdn.count(), 0);
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    assert_eq!(task_row(&state, &task).retry_request(), Some(crate::downloads::RetryRequest::Resource { request: pinned }));
    (root, state, task, other)
}

#[test]
fn registered_create_restarts_into_its_own_instance_and_keeps_the_pin() {
    use crate::downloads::RetryRequest;
    let (root, state, task, other) = interrupt_registered_create();
    let instance = state.snapshot().unwrap().instances.remove(0);
    drop(state);
    let state = LauncherState::load_from(root.clone()).unwrap();
    let row = task_row(&state, &task);
    assert!(state.snapshot().unwrap().pending_resource_creation.is_none());
    let pinned = create_request(ResourceSource::Modrinth, "mod", None, Some("chosen"));
    assert_eq!(task_row(&state, &other).retry_request(), Some(RetryRequest::Resource { request: pinned.clone() }));
    assert_eq!(row.status, "interrupted");
    assert!(row.retryable);
    let expected = crate::resource_paths::into_instance(pinned, &instance);
    drop(state);
    // A second restart must use the reconciled journal too.
    let state = Arc::new(LauncherState::load_from(root.clone()).unwrap());
    let (retry, planned) = state.control.queue_retry(&task).unwrap();
    assert_eq!(planned, RetryRequest::Resource { request: expected.clone() });
    let cdn = RangeServer::new(vec![Scripted::ok(b"chosen", "\"m\"")]);
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("chosen", 2, &cdn, b"chosen"))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    run(&state, &retry, expected).unwrap().installed().unwrap();
    assert_eq!(fs::read(instance_mods(&state, &instance.id).join("chosen.jar")).unwrap(), b"chosen");
    assert!(!root.join("mods").exists());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn registered_create_refuses_a_different_file_in_the_old_journal() {
    let (root, state, task, _) = interrupt_registered_create();
    let request = create_request(ResourceSource::Modrinth, "mod", None, Some("different"));
    state.control.set_retry(&task, Some(crate::downloads::RetryRequest::Resource { request }));
    drop(state);
    let state = LauncherState::load_from(root.clone()).unwrap();
    let row = task_row(&state, &task);
    drop(state);
    cleanup_fixture(root);
    assert!(!row.retryable);
}

#[test]
fn registered_create_does_not_adopt_an_unrelated_profile_in_the_same_directory() {
    let (root, state, task, _) = interrupt_registered_create();
    drop(state);
    fs::write(root.join("versions/Fixture/Fixture.json"), br#"{"id":"Fixture","inheritsFrom":"1.21.1"}"#).unwrap();
    let state = LauncherState::load_from(root.clone()).unwrap();
    let row = task_row(&state, &task);
    drop(state);
    cleanup_fixture(root);
    assert!(!row.retryable);
}

#[test]
fn registered_create_refuses_a_reused_registration_before_restart() {
    let (root, state, task, _) = interrupt_registered_create();
    let original = state.snapshot().unwrap().instances.remove(0);
    fs::rename(&original.game_directory, root.join("previous")).unwrap();
    let replacement = crate::instance_creation::create_instance_from_version_inner(
        &state, Some(original.version_id.clone()), "fabric-test".into(),
    ).unwrap();
    assert_eq!(original.id, replacement.id);
    assert_ne!(original.created_at, replacement.created_at);
    drop(state);
    let state = LauncherState::load_from(root.clone()).unwrap();
    let row = task_row(&state, &task);
    let retry = state.control.queue_retry(&task);
    drop(state);
    cleanup_fixture(root);
    assert!(!row.retryable);
    assert_eq!(retry.unwrap_err(), crate::downloads::RETRY_UNSUPPORTED);
}

#[test]
fn u0256_a_create_whose_instance_exists_is_retried_into_it_even_after_a_crash() {
    let (root, state) = resource_fixture();
    let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
    // "latest" resolves to "newer"; the instance is made; then the download fails.
    let cdn = RangeServer::new(vec![Scripted::status(404)]);
    let api = RangeServer::new(vec![
        modrinth_project(),
        json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let create = create_request(ResourceSource::Modrinth, "mod", None, None);
    let task = state.control.reserve_resource(create.clone()).unwrap();
    let error = run(&state, &task, create.clone()).err().unwrap();
    assert_eq!(error.code, "resource.installAfterCreate");
    let instances = state.snapshot().unwrap().instances;
    assert_eq!(instances.len(), 1);
    let existing = ResourceRequest {
        target: ReservedTarget::Existing {
            version_id: instances[0].version_id.clone(), instance_id: Some(instances[0].id.clone()), file_id: None, resource_version_id: Some("newer".into()),
        },
        ..create
    };
    // Recorded when the instance was made, before the install, and saved at
    // once (u0256_a_replaced_payload_is_saved_at_once), so a crash keeps it too.
    let row = task_row(&state, &task);
    assert_eq!(row.retry_request(), Some(crate::downloads::RetryRequest::Resource { request: existing.clone() }));
    assert!(row.retryable);
    drop((endpoints, api, cdn));

    let (retried, planned) = state.control.queue_retry(&task).unwrap();
    assert_eq!(planned, crate::downloads::RetryRequest::Resource { request: existing.clone() });
    let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
    let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, newer))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    run(&state, &retried, existing).unwrap().installed().unwrap();
    assert_eq!(fs::read(instance_mods(&state, &instances[0].id).join("newer.jar")).unwrap(), newer);
    assert_eq!(state.snapshot().unwrap().instances.len(), 1, "no second instance");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn u0256_a_create_that_fails_before_its_instance_stays_a_pinned_create() {
    let (root, state) = resource_fixture();
    let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
    let cdn = RangeServer::new(vec![]);
    let api = RangeServer::new(vec![
        modrinth_project(),
        json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
    ]);
    // No stand-in for the loader step and no window: it fails before the instance.
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let create = create_request(ResourceSource::Modrinth, "mod", None, None);
    let task = state.control.reserve_resource(create.clone()).unwrap();
    assert!(run(&state, &task, create.clone()).is_err());
    assert!(state.snapshot().unwrap().instances.is_empty());
    let row = task_row(&state, &task);
    let pinned = create_request(ResourceSource::Modrinth, "mod", None, Some("newer"));
    assert_eq!((row.retryable, row.retry_request()), (true, Some(crate::downloads::RetryRequest::Resource { request: pinned })));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn u0256_a_pinned_shader_create_accepts_the_version_a_latest_run_chose() {
    let (root, state) = resource_fixture();
    let bytes = b"shader pack".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"s\"")]);
    // The newest 1.21.1 version declares only OptiFine; a "latest" Fabric create accepts it.
    let mut version = modrinth_version("optifine-only", 1, &cdn, bytes);
    version["loaders"] = serde_json::json!(["optifine"]);
    version["files"][0]["filename"] = "optifine-only.zip".into();
    version["files"][0]["url"] = format!("http://cdn.modrinth.com:{}/data/optifine-only.zip", port(&cdn)).into();
    let project = json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "shader"}));
    let api = RangeServer::new(vec![project, json(version)]);
    let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
    let request = create_request(ResourceSource::Modrinth, "shader", None, Some("optifine-only"));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let created = run(&state, &task, request).unwrap().created().unwrap();
    let shaders = resource_target(&state, &created.instance.version_id, Some(&created.instance.id), ResourceKind::Shader).unwrap().directory;
    assert_eq!(fs::read(shaders.join("optifine-only.zip")).unwrap(), bytes);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c7_every_resource_install_takes_the_one_request_path() {
    let resources = crate::storage::executable_source(include_str!("../resources.rs"));
    let curseforge = crate::storage::executable_source(concat!(
        include_str!("../curseforge.rs"),
        include_str!("../resources.rs"),
    ));
    let downloads = crate::storage::executable_source(include_str!("../download_commands.rs"));
    let body = |source: &str, marker: &str| -> String {
        source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0.to_owned()
    };
    for (source, command) in [
        (&resources, "pub async fn install_resource("),
        (&resources, "pub async fn create_instance_for_resource("),
        (&curseforge, "pub async fn install_curseforge_resource("),
    ] {
        let body = body(source, command);
        assert!(body.contains("run_resource_request("), "{command}");
        assert!(!body.contains("with_reserved_resource_task("), "{command} installs only through the request path");
    }
    let run = body(&resources, "pub(crate) async fn run_resource_request(");
    let flat: String = run.split_whitespace().collect::<Vec<_>>().join(" ");
    for arm in [
        "(ResourceSource::Modrinth, true) => ResourceOutcome::Installed(install_modrinth(",
        "(ResourceSource::Curseforge, true) => { ResourceOutcome::Installed(crate::curseforge::install_curseforge(",
        "(ResourceSource::Modrinth, false) => ResourceOutcome::Created(create_with_modrinth(",
        "(ResourceSource::Curseforge, false) => { ResourceOutcome::Created(crate::curseforge::create_with_pinned_file(",
    ] {
        assert!(flat.contains(arm), "{arm}");
    }
    let validated = run.find("validate_resource_request(&request)?;").unwrap();
    for arm in ["install_modrinth(", "crate::curseforge::install_curseforge(", "create_with_modrinth(", "crate::curseforge::create_with_pinned_file("] {
        assert!(validated < run.find(arm).unwrap_or_else(|| panic!("{arm}")), "{arm}");
    }
    for (source, marker) in [
        (&resources, "async fn install_modrinth("),
        (&resources, "async fn create_with_modrinth("),
        (&curseforge, "pub(crate) async fn install_curseforge("),
        (&curseforge, "pub(crate) async fn create_with_pinned_file("),
    ] {
        assert!(body(source, marker).contains("with_reserved_resource_task("), "{marker}");
    }
    assert!(body(&downloads, "fn spawn_retry(").contains("crate::resources::run_queued_resource(app, state, id, request)"));
    let queued = body(&resources, "pub(crate) async fn run_queued_resource(");
    assert!(queued.find("run_resource_request(&state, Some(&app), &task, request)").unwrap() < queued.find("state.control.finish(&task").unwrap());
}

// ---- C8: CurseForge replacement, updates, retries and caching ------------

fn c8_jar_bytes(mod_id: &str) -> Vec<u8> {
    c8_jar(mod_id, "1")
}

/// A jar declaring `mod_id`; each `version` gives different bytes.
fn c8_jar(mod_id: &str, version: &str) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "fabric.mod.json",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(format!(r#"{{"id":"{mod_id}","version":"{version}"}}"#).as_bytes())
        .unwrap();
    zip.finish().unwrap().into_inner()
}

fn c8_snapshot(directory: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_file())
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

fn c8_fingerprint_of(file: serde_json::Value, bytes: &[u8]) -> serde_json::Value {
    let mut file = file;
    file["fileFingerprint"] =
        crate::curseforge_fingerprint::fingerprint_bytes(bytes).into();
    file
}

fn c8_fingerprint_answer(file: serde_json::Value) -> Scripted {
    json(serde_json::json!({
        "data": {"exactMatches": [{"id": 456, "file": file}]}
    }))
}

/// A project answer (`{"data": {...}}`) as the batch lookup (POST mods) lists it.
fn c8_listed(project: serde_json::Value) -> Scripted {
    json(serde_json::json!({"data": [project["data"].clone()]}))
}

/// The fixture project as the batch lookup lists it.
fn c8_project_list() -> Scripted {
    c8_listed(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    }}))
}

fn c8_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn c8_expect_error<T, E>(result: Result<T, E>, context: &str) -> E {
    match result {
        Ok(_) => panic!("{context} unexpectedly succeeded"),
        Err(error) => error,
    }
}

#[test]
fn c8_installing_another_version_replaces_the_enabled_copy_in_one_journaled_commit() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    // Every copy has its own bytes, so a skipped download, a renamed old copy
    // or a rewritten disabled copy shows up below.
    let enabled_bytes = c8_jar("example", "2");
    let third_bytes = c8_jar("example", "3");
    let disabled_bytes = c8_jar("example", "0");
    let unknown_bytes = b"not a jar".to_vec();
    let other_bytes = c8_jar_bytes("other");
    fs::write(directory.join("example-2.jar"), &enabled_bytes).unwrap();
    fs::write(directory.join("example-3.jar"), &third_bytes).unwrap();
    fs::write(directory.join("example-0.jar.disabled"), &disabled_bytes).unwrap();
    fs::write(directory.join("unknown.jar"), &unknown_bytes).unwrap();
    fs::write(directory.join("other.jar"), &other_bytes).unwrap();

    let new_bytes = c8_jar("example", "1");
    let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"e\"")]);
    let file_id = 1001_u64;
    let file = curseforge_file(file_id, "example-1.jar", 2, &cdn, &new_bytes);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(file_id),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    let update_id = installed
        .update_id
        .clone()
        .expect("the replacement is journaled");
    assert_eq!(installed.file_name, "example-1.jar");
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("example-2.jar") && warning.contains("example-3.jar")),
        "{:?}",
        installed.warning
    );
    assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), new_bytes);
    assert_eq!(cdn.count(), 1, "the new file is downloaded");
    assert!(!directory.join("example-2.jar").exists());
    assert!(!directory.join("example-3.jar").exists());
    assert_eq!(
        fs::read(directory.join("example-0.jar.disabled")).unwrap(),
        disabled_bytes
    );
    assert_eq!(fs::read(directory.join("unknown.jar")).unwrap(), unknown_bytes);
    assert_eq!(fs::read(directory.join("other.jar")).unwrap(), other_bytes);
    let journals = journals(&state);
    assert_eq!(journals.len(), 1, "{journals:?}");
    let journal: serde_json::Value = serde_json::from_str(&journals[0]).unwrap();
    assert_eq!(journal["projects"], serde_json::json!(["cf:456"]));

    let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
    assert_eq!(rolled_back.status, "rolledBack");
    assert_eq!(
        fs::read(directory.join("example-2.jar")).unwrap(),
        enabled_bytes,
        "rollback restores the replaced file byte for byte"
    );
    assert_eq!(
        fs::read(directory.join("example-3.jar")).unwrap(),
        third_bytes,
        "rollback restores the second enabled copy too"
    );
    assert!(!directory.join("example-1.jar").exists());
    assert_eq!(
        fs::read(directory.join("example-0.jar.disabled")).unwrap(),
        disabled_bytes
    );
    assert_eq!(fs::read(directory.join("unknown.jar")).unwrap(), unknown_bytes);
    assert_eq!(fs::read(directory.join("other.jar")).unwrap(), other_bytes);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_update_check_offers_the_newest_release_and_skips_modrinth_files() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"local curseforge update fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(
        curseforge_file(1000, "a.jar", 1, &cdn, bytes),
        bytes,
    );
    let mut current_page = c8_fingerprint_of(
        curseforge_file(1000, "a.jar", 1, &cdn, bytes),
        bytes,
    );
    current_page["releaseType"] = serde_json::json!(1);
    let mut newest = curseforge_file(1001, "a-1001.jar", 2, &cdn, b"new release".as_slice());
    newest["releaseType"] = serde_json::json!(1);
    let mut beta = curseforge_file(1002, "a-1002.jar", 3, &cdn, b"new beta".as_slice());
    beta["releaseType"] = serde_json::json!(2);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": [current_page, newest, beta]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, "curseforge");
    assert_eq!(rows[0].new_file_id, Some(1001));
    assert!(!rows[0].manual_only);
    assert!(rows[0].enabled);
    assert_eq!(api.count(), 3);
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"), "projects are looked up in one batch");

    let skip: HashSet<String> = ["a.jar".to_owned()].into_iter().collect();
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &skip,
        ))
        .unwrap();
    assert!(rows.is_empty());
    assert!(!skipped);
    assert_eq!(api.count(), 3, "a skipped file is never fingerprinted");

    if crate::curseforge_key::builtin_cf_key().is_none() {
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", "").unwrap();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge_updates::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(rows.is_empty());
        assert!(skipped);
        assert_eq!(api.count(), 3, "without a key nothing is requested");
    }
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_fingerprint_match_with_the_wrong_size_or_sha1_is_not_an_identity() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"fingerprint identity fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let identity =
        c8_fingerprint_of(curseforge_file(1000, "a.jar", 1, &cdn, bytes), bytes);
    let runtime = c8_runtime();
    for (label, matched) in [
        ("wrong size", {
            let mut file = identity.clone();
            file["fileLength"] = serde_json::json!(bytes.len() + 1);
            file
        }),
        ("wrong sha1", {
            let mut file = identity.clone();
            file["hashes"][0]["value"] = serde_json::json!("0".repeat(40));
            file
        }),
        ("another mod", {
            let mut file = identity.clone();
            file["modId"] = serde_json::json!(789);
            file
        }),
        ("another game", {
            let mut file = identity.clone();
            file["gameId"] = serde_json::json!(1);
            file
        }),
    ] {
        let api = RangeServer::new(vec![c8_fingerprint_answer(matched)]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge_updates::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(rows.is_empty(), "{label}");
        assert!(!skipped);
        assert_eq!(
            api.header(0, ":path").as_deref(),
            Some("/fingerprints/432"),
            "{label}: the game's fingerprint endpoint"
        );
        assert_eq!(
            api.count(),
            1,
            "{label}: an unverified match must not be looked up"
        );
        drop(endpoints);
    }
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_file_the_author_keeps_on_curseforge_is_a_manual_update() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = b"old manual download".as_slice();
    fs::write(directory.join("old.jar"), old_bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(
        curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
        old_bytes,
    );
    let mut newest = curseforge_file(
        1001,
        "new.jar",
        2,
        &cdn,
        b"new manual download".as_slice(),
    );
    newest["releaseType"] = serde_json::json!(1);
    let project_page = "https://www.curseforge.com/minecraft/mc-mods/fixture";
    let project = serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": false,
        "links": {"websiteUrl": project_page}
    }});
    let runtime = c8_runtime();
    let run_updates = |project: serde_json::Value, files: Vec<serde_json::Value>| {
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current.clone()),
            c8_listed(project),
            json(serde_json::json!({"data": files})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge_updates::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        drop(endpoints);
        rows
    };

    let rows = run_updates(project.clone(), vec![current.clone(), newest.clone()]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].manual_only);
    assert_eq!(rows[0].project_url.as_deref(), Some(project_page));
    assert_eq!(rows[0].new_file_id, Some(1001));

    let mut allowed = project.clone();
    allowed["data"]["allowModDistribution"] = serde_json::json!(true);
    let mut without_url = newest.clone();
    without_url.as_object_mut().unwrap().remove("downloadUrl");
    let rows = run_updates(allowed, vec![current.clone(), without_url]);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].manual_only);
    assert_eq!(rows[0].project_url.as_deref(), Some(project_page));

    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current.clone()),
        json(project.clone()),
        json(serde_json::json!({"data": newest})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let before = c8_snapshot(&directory);
    let error = c8_expect_error(
        runtime.block_on(crate::curseforge_updates::update_one(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            "old.jar",
            1001,
            None,
        )),
        "an update the author keeps manual",
    );
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("禁止第三方分发")),
        "{error:?}"
    );
    assert_eq!(c8_snapshot(&directory), before);
    assert!(journals(&state).is_empty());
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_update_keeps_a_disabled_file_disabled_and_a_foreign_file_changes_nothing() {
    {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = b"old disabled file".as_slice();
        fs::write(directory.join("old.jar.DISABLED"), old_bytes).unwrap();
        let new_bytes = b"new file for a disabled slot".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(new_bytes, "\"n\"")]);
        let current = c8_fingerprint_of(
            curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
            old_bytes,
        );
        let new_file = curseforge_file(1001, "new.jar", 2, &cdn, new_bytes);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current.clone()),
            curseforge_project(),
            json(serde_json::json!({"data": new_file})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let installed = runtime
            .block_on(crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "old.jar.DISABLED",
                1001,
                None,
            ))
            .unwrap();
        assert_eq!(installed.file_name, "new.jar.disabled");
        assert!(installed.update_id.is_some());
        assert!(!directory.join("old.jar.DISABLED").exists());
        assert_eq!(
            fs::read(directory.join("new.jar.disabled")).unwrap(),
            new_bytes
        );
        assert_eq!(journals(&state).len(), 1);
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = b"foreign update current".as_slice();
        fs::write(directory.join("old.jar"), old_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
            old_bytes,
        );
        let mut foreign =
            curseforge_file(1001, "new.jar", 2, &cdn, b"foreign new file".as_slice());
        foreign["modId"] = serde_json::json!(789);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            curseforge_project(),
            json(serde_json::json!({"data": foreign})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let runtime = c8_runtime();
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "old.jar",
                1001,
                None,
            )),
            "an update with a file from another mod",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("文件不属于所选项目")),
            "{error:?}"
        );
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("foreign.jar"), b"nobody can identify this").unwrap();
        let cdn = RangeServer::new(Vec::new());
        let api = RangeServer::new(vec![json(serde_json::json!({
            "data": {"exactMatches": []}
        }))]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let runtime = c8_runtime();
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "foreign.jar",
                1001,
                None,
            )),
            "an update of an unidentified file",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("无法确认此文件的 CurseForge 身份")),
            "{error:?}"
        );
        assert_eq!(api.count(), 1);
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }
}

#[test]
fn c8_requests_retry_after_429_and_answers_are_cached() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"retry and cache fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(
        curseforge_file(1000, "a.jar", 1, &cdn, bytes),
        bytes,
    );
    let mut current_page = current.clone();
    current_page["releaseType"] = serde_json::json!(1);
    let mut newest = curseforge_file(
        1001,
        "new.jar",
        2,
        &cdn,
        b"new retried file".as_slice(),
    );
    newest["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        Scripted::status(429).with_headers(vec![("Retry-After", "0".into())]),
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": [current_page, newest]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].new_file_id, Some(1001));
    assert_eq!(
        api.count(),
        4,
        "one retried fingerprint request and the three answers"
    );

    let (rows, _, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].new_file_id, Some(1001));
    assert_eq!(
        api.count(),
        4,
        "the same requests are served from the answer cache"
    );
    drop(endpoints);

    let api = RangeServer::new(vec![
        Scripted::status(401),
        Scripted::status(401),
        Scripted::status(401),
        Scripted::status(401),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let error = c8_expect_error(
        runtime.block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        )),
        "a 401 answer",
    );
    assert!(error.contains("拒绝访问"), "{error}");
    assert_eq!(api.count(), 1, "401 is final and is not retried");
    drop(endpoints);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_staged_replace_sets_aside_the_same_mod_but_refuses_another() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "fabric.mod.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(br#"{"id":"example","version":"old"}"#).unwrap();
        zip.finish().unwrap().into_inner()
    };
    fs::write(directory.join("example.jar"), &old_bytes).unwrap();
    let new_bytes = c8_jar_bytes("example");
    // One answer for this install, one for the refused second attempt below.
    let cdn = RangeServer::new(vec![
        Scripted::ok(&new_bytes, "\"e\""),
        Scripted::ok(&new_bytes, "\"e\""),
    ]);
    let file = curseforge_file(1001, "example.jar", 2, &cdn, &new_bytes);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file.clone()})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(1001),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request.clone())
        .unwrap()
        .installed()
        .unwrap();
    let update_id = installed
        .update_id
        .clone()
        .expect("the replaced file is journaled");
    assert_eq!(installed.file_name, "example.jar");
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("example.jar")),
        "{:?}",
        installed.warning
    );
    assert_eq!(fs::read(directory.join("example.jar")).unwrap(), new_bytes);
    let found = journals(&state);
    assert_eq!(found.len(), 1, "{found:?}");
    let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
    let history = directory
        .parent()
        .unwrap()
        .join(".launcher-resource-history")
        .join("mods");
    let transaction = history.join(journal["id"].as_str().unwrap());
    assert_eq!(
        fs::read(transaction.join("before").join("example.jar")).unwrap(),
        old_bytes,
        "the previous copy is in the journal"
    );
    let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
    assert_eq!(rolled_back.status, "rolledBack");
    assert_eq!(
        fs::read(directory.join("example.jar")).unwrap(),
        old_bytes,
        "rollback restores the old bytes byte for byte"
    );
    drop(_endpoints);

    // A same-named JAR declaring another mod is not a duplicate of the file
    // being installed, so it is still refused and the live folder is unchanged.
    let other_bytes = c8_jar_bytes("other");
    fs::write(directory.join("example.jar"), &other_bytes).unwrap();
    let before = c8_snapshot(&directory);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = c8_expect_error(
        run(&state, &task, request),
        "a same-named jar of another mod",
    );
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("同名文件")),
        "{error:?}"
    );
    assert_eq!(c8_snapshot(&directory), before, "the refused install changes nothing");
    assert_eq!(journals(&state).len(), 1, "the refused install makes no journal");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_an_exact_file_with_another_enabled_copy_is_journaled_and_rolls_back() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = c8_jar_bytes("example");
    let copy_bytes = {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "fabric.mod.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(br#"{"id":"example","version":"copy"}"#).unwrap();
        zip.finish().unwrap().into_inner()
    };
    fs::write(directory.join("example-1.jar"), &bytes).unwrap();
    fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let file_id = 2001_u64;
    let file = curseforge_file(file_id, "example-1.jar", 2, &cdn, &bytes);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file.clone()})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(file_id),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request.clone())
        .unwrap()
        .installed()
        .unwrap();
    let update_id = installed
        .update_id
        .clone()
        .expect("another enabled copy makes this a journaled replace");
    assert_eq!(installed.file_name, "example-1.jar");
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("example-2.jar")),
        "{:?}",
        installed.warning
    );
    assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), bytes);
    assert!(!directory.join("example-2.jar").exists());
    assert_eq!(journals(&state).len(), 1);
    let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
    assert_eq!(rolled_back.status, "rolledBack");
    assert_eq!(
        fs::read(directory.join("example-2.jar")).unwrap(),
        copy_bytes,
        "rollback restores the enabled copy that was set aside"
    );
    drop(_endpoints);

    // With no other enabled copy the same install is an already-selected
    // version: no journal and no directory change.
    fs::remove_file(directory.join("example-2.jar")).unwrap();
    let before = c8_snapshot(&directory);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "example-1.jar");
    assert!(installed.update_id.is_none(), "the exact version alone is already installed");
    assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
    assert_eq!(c8_snapshot(&directory), before);
    assert_eq!(journals(&state).len(), 1, "no second journal is made");
    assert_eq!(cdn.count(), 0, "the exact file needs no download");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_disabled_update_leaves_enabled_copies_and_refuses_a_new_name() {
    {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        let duplicate_bytes = c8_jar("example", "9");
        let new_bytes = c8_jar("example", "new");
        fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
        fs::write(directory.join("example-9.jar"), &duplicate_bytes).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"n\"")]);
        let current = c8_fingerprint_of(
            curseforge_file(3000, "old.jar", 1, &cdn, &old_bytes),
            &old_bytes,
        );
        let new_file = curseforge_file(3001, "new.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            curseforge_project(),
            json(serde_json::json!({"data": new_file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let installed = runtime
            .block_on(crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "old.jar.disabled",
                3001,
                None,
            ))
            .unwrap();
        assert_eq!(installed.file_name, "new.jar.disabled");
        assert!(installed.update_id.is_some());
        assert!(!directory.join("old.jar.disabled").exists());
        assert_eq!(
            fs::read(directory.join("new.jar.disabled")).unwrap(),
            new_bytes
        );
        assert_eq!(
            fs::read(directory.join("example-9.jar")).unwrap(),
            duplicate_bytes,
            "the enabled copy is untouched"
        );
        assert!(
            directory.join("example-9.jar").exists(),
            "the enabled copy stays enabled"
        );
        assert_eq!(journals(&state).len(), 1);
        drop(state);
        cleanup_fixture(root);
    }

    {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        let blocked_bytes = c8_jar("example", "blocked");
        let new_bytes = c8_jar("example", "new");
        fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
        fs::write(directory.join("new.jar"), &blocked_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(3100, "old.jar", 1, &cdn, &old_bytes),
            &old_bytes,
        );
        let new_file = curseforge_file(3101, "new.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            curseforge_project(),
            json(serde_json::json!({"data": new_file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let runtime = c8_runtime();
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "old.jar.disabled",
                3101,
                None,
            )),
            "a disabled update whose new name already exists",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("同名文件")),
            "{error:?}"
        );
        assert_eq!(c8_snapshot(&directory), before);
        assert!(
            journals(&state).is_empty(),
            "the refused update leaves no journal"
        );
        drop(state);
        cleanup_fixture(root);
    }
}

#[test]
fn curseforge_update_cannot_use_a_higher_id_as_a_later_time() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a.jar"), b"old").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
    let current = c8_fingerprint_of(curseforge_file(4000, "a.jar", 10, &cdn, b"old"), b"old");
    let mut candidate = curseforge_file(4001, "b.jar", 10, &cdn, b"new");
    candidate["releaseType"] = 1.into();
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current), c8_project_list(),
        json(serde_json::json!({"data": [candidate]})), curseforge_project(),
        json(serde_json::json!({"data": candidate})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, _, _) = runtime.block_on(crate::curseforge_updates::curseforge_updates(
        &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &HashSet::new(),
    )).unwrap();
    let applied = runtime.block_on(crate::curseforge_updates::update_one(
        &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "a.jar", 4001, None,
    ));
    drop(state);
    cleanup_fixture(root);
    assert_eq!((rows.len(), applied.is_ok(), cdn.count()), (0, false, 0));
}

#[test]
fn curseforge_update_rechecks_the_identified_bytes_in_the_stage() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("a.jar");
    fs::write(&path, b"old").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
    let current = c8_fingerprint_of(curseforge_file(4000, "a.jar", 10, &cdn, b"old"), b"old");
    let candidate = curseforge_file(4001, "b.jar", 11, &cdn, b"new");
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current), curseforge_project(),
        json(serde_json::json!({"data": candidate})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let applied = c8_runtime().block_on(async {
        let mut update = std::pin::pin!(crate::curseforge_updates::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "a.jar", 4001, None,
        ));
        while api.count() == 0 {
            assert!(futures_util::poll!(&mut update).is_pending());
            tokio::task::yield_now().await;
        }
        fs::write(&path, b"own").unwrap();
        update.await
    });
    let retained = fs::read(&path);
    drop(state);
    cleanup_fixture(root);
    let error = applied.err().expect("an unrelated replacement was displaced");
    assert_eq!(error.code, "resource.planChanged");
    assert_eq!(cdn.count(), 0);
    assert_eq!(retained.unwrap(), b"own");
}

#[test]
fn c8_an_older_file_is_not_an_update_and_never_downgrades() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"current later file".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(
        curseforge_file(4000, "a.jar", 20, &cdn, bytes),
        bytes,
    );
    let mut current_page = curseforge_file(4000, "a.jar", 20, &cdn, bytes);
    current_page["releaseType"] = serde_json::json!(1);
    let mut older = curseforge_file(4001, "older.jar", 10, &cdn, b"older release".as_slice());
    older["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": [current_page, older.clone()]})),
        curseforge_project(),
        json(serde_json::json!({"data": older})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert!(rows.is_empty(), "an older release is not an update");
    let before = c8_snapshot(&directory);
    let error = c8_expect_error(
        runtime.block_on(crate::curseforge_updates::update_one(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            "a.jar",
            4001,
            None,
        )),
        "an update to an older file",
    );
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("更新不会降级")),
        "{error:?}"
    );
    assert_eq!(c8_snapshot(&directory), before);
    assert!(journals(&state).is_empty());
    assert_eq!(api.count(), 5);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_no_beta_or_alpha_fallback_for_a_release() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"release only current".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(
        curseforge_file(5000, "a.jar", 1, &cdn, bytes),
        bytes,
    );
    let mut current_page = curseforge_file(5000, "a.jar", 1, &cdn, bytes);
    current_page["releaseType"] = serde_json::json!(1);
    let mut beta = curseforge_file(5001, "beta.jar", 2, &cdn, b"newer beta".as_slice());
    beta["releaseType"] = serde_json::json!(2);
    let mut alpha = curseforge_file(5002, "alpha.jar", 3, &cdn, b"newer alpha".as_slice());
    alpha["releaseType"] = serde_json::json!(3);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": [current_page, beta, alpha]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert!(rows.is_empty(), "a newer beta or alpha is not offered as an update");
    assert_eq!(api.count(), 3);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_curseforge_failure_keeps_modrinth_rows_but_a_cancel_stops_the_check() {
    let row = || resource_transactions::ResourceUpdate {
        file_name: "a.jar".into(),
        name: "Fixture".into(),
        current_version: "1".into(),
        new_version: "2".into(),
        project_id: "456".into(),
        new_version_id: "2".into(),
        enabled: true,
        source: "modrinth".into(),
        new_file_id: None,
        manual_only: false,
        project_url: None,
    };
    let (rows, skipped, incomplete, error) = curseforge_part(Ok((vec![row()], true, false))).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(skipped && !incomplete);
    assert!(error.is_none());

    let error = c8_expect_error(
        curseforge_part(Err(CANCELLED.into())),
        "a cancelled update check",
    );
    assert_eq!(error.code, "download.cancelled");

    let (rows, skipped, incomplete, error) = curseforge_part(Err("CurseForge 请求失败（HTTP 500）".into())).unwrap();
    assert!(rows.is_empty());
    assert!(!skipped && !incomplete);
    assert_eq!(error.as_deref(), Some("CurseForge 请求失败（HTTP 500）"));
}

#[test]
fn c8_a_file_verified_under_two_mods_is_not_an_identity() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"ambiguous local file".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let first = c8_fingerprint_of(curseforge_file(6000, "a.jar", 1, &cdn, bytes), bytes);
    let mut second = c8_fingerprint_of(curseforge_file(6001, "a.jar", 1, &cdn, bytes), bytes);
    second["modId"] = serde_json::json!(789);
    let api = RangeServer::new(vec![json(serde_json::json!({
        "data": {"exactMatches": [
            {"id": 456, "file": first},
            {"id": 789, "file": second},
        ]}
    }))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert!(rows.is_empty(), "the same bytes under two mods identify neither");
    assert_eq!(api.count(), 1, "an ambiguous identity makes no project request");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_bad_folder_entries_do_not_stop_the_update_check() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = root.join("m");
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"identified among bad entries".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    fs::create_dir(directory.join("x.jar")).unwrap();
    let bad_name = format!("{}.jar", "z".repeat(157));
    assert!(validate_id(&bad_name).is_err());
    fs::write(directory.join(&bad_name), b"invalid name").unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(curseforge_file(7000, "a.jar", 1, &cdn, bytes), bytes);
    let mut newer = curseforge_file(7001, "a-new.jar", 2, &cdn, b"new release".as_slice());
    newer["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({
            "data": [curseforge_file(7000, "a.jar", 1, &cdn, bytes), newer]
        })),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert_eq!(rows.len(), 1, "the readable identified file is still checked");
    assert_eq!(rows[0].file_name, "a.jar");
    assert_eq!(rows[0].new_file_id, Some(7001));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_the_project_page_rejects_missing_insecure_and_credentialed_links() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"project page fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(curseforge_file(8000, "a.jar", 1, &cdn, bytes), bytes);
    let current_page = curseforge_file(8000, "a.jar", 1, &cdn, bytes);
    let mut newest = curseforge_file(8001, "a-new.jar", 2, &cdn, b"new release".as_slice());
    newest["releaseType"] = serde_json::json!(1);
    newest.as_object_mut().unwrap().remove("downloadUrl");
    let project = |link: Option<&str>| {
        let mut project = serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        }});
        if let Some(link) = link {
            project["data"]["links"] = serde_json::json!({"websiteUrl": link});
        }
        project
    };
    let fallback = "https://www.curseforge.com/projects/456";
    let runtime = c8_runtime();
    for (label, link, expected) in [
        ("missing", None, fallback),
        ("http", Some("http://www.curseforge.com/minecraft/mc-mods/x"), fallback),
        (
            "userinfo",
            Some("https://user@www.curseforge.com/minecraft/mc-mods/x"),
            fallback,
        ),
        (
            "valid",
            Some("https://www.curseforge.com/minecraft/mc-mods/x"),
            "https://www.curseforge.com/minecraft/mc-mods/x",
        ),
    ] {
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current.clone()),
            c8_listed(project(link)),
            json(serde_json::json!({"data": [current_page.clone(), newest.clone()]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge_updates::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped, "{label}");
        assert_eq!(rows.len(), 1, "{label}");
        assert!(rows[0].manual_only, "{label}");
        assert_eq!(rows[0].project_url.as_deref(), Some(expected), "{label}");
        drop(endpoints);
    }
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_curseforge_page_limit_keeps_other_projects_updates() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let local = |name: &str, project: u64, id: u64| {
        let bytes = name.as_bytes();
        fs::write(directory.join(name), bytes).unwrap();
        let mut file = c8_fingerprint_of(curseforge_file(id, name, 1, &cdn, bytes), bytes);
        file["modId"] = project.into();
        serde_json::json!({"id": project, "file": file})
    };
    let project = |id: u64| serde_json::json!({
        "id": id, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    });
    let mut answers = vec![
        json(serde_json::json!({"data": {"exactMatches": [local("a.jar", 456, 1), local("b.jar", 789, 2)]}})),
        json(serde_json::json!({"data": [project(456), project(789)]})),
    ];
    for page in 0..10 {
        let files: Vec<_> = (0..50).map(|index| {
            let mut beta = curseforge_file(100 + page * 50 + index, "beta.jar", 3, &cdn, b"beta");
            beta["releaseType"] = 2.into();
            beta
        }).collect();
        answers.push(json(serde_json::json!({"data": files, "pagination": {"totalCount": 502}})));
    }
    let mut release = curseforge_file(901, "release.jar", 2, &cdn, b"release");
    release["modId"] = 789.into();
    release["releaseType"] = 1.into();
    answers.push(json(serde_json::json!({"data": [release]})));
    let api = RangeServer::new(answers);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime().block_on(crate::curseforge_updates::curseforge_updates(
        &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &HashSet::new(),
    ));
    let (rows, skipped, incomplete, error) = curseforge_part(result).unwrap();
    assert!(incomplete && !skipped && error.is_none(), "{error:?}");
    assert_eq!(rows.iter().map(|row| row.new_file_id).collect::<Vec<_>>(), [Some(901)]);
    assert_eq!(api.count(), 13);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_release_on_a_later_file_page_is_offered() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"paged update fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(curseforge_file(9000, "a.jar", 1, &cdn, bytes), bytes);
    let current_page = curseforge_file(9000, "a.jar", 1, &cdn, bytes);
    let betas: Vec<_> = (0..50_u64)
        .map(|index| {
            let mut beta = curseforge_file(
                9100 + index,
                &format!("beta-{index}.jar"),
                10,
                &cdn,
                b"beta release".as_slice(),
            );
            beta["releaseType"] = serde_json::json!(2);
            beta
        })
        .collect();
    let mut release = curseforge_file(9200, "release.jar", 2, &cdn, b"release file".as_slice());
    release["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        c8_project_list(),
        json(serde_json::json!({"data": betas})),
        json(serde_json::json!({"data": [release, current_page]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].new_file_id, Some(9200));
    assert!(
        api.header(2, ":path")
            .as_deref()
            .is_some_and(|path| path.contains("index=0")),
        "{:?}",
        api.header(2, ":path")
    );
    assert!(
        api.header(3, ":path")
            .as_deref()
            .is_some_and(|path| path.contains("index=50")),
        "{:?}",
        api.header(3, ":path")
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_retry_classes_and_retry_after_on_5xx() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a.jar"), b"retry fixture").unwrap();
    let cdn = RangeServer::new(Vec::new());
    let runtime = c8_runtime();
    let run_check = |api: &RangeServer| {
        let _endpoints = Endpoints::set(&state, api, &cdn);
        runtime.block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
    };

    for (status, label) in [(403_u16, "拒绝访问"), (404, "不存在")] {
        let api = RangeServer::new(vec![Scripted::status(status)]);
        let error = c8_expect_error(run_check(&api), "a final CurseForge error");
        assert!(error.contains(label), "{status}: {error}");
        assert_eq!(api.count(), 1, "HTTP {status} is not retried");
    }

    let api = RangeServer::new((0..4).map(|_| Scripted::status(503)).collect());
    let error = c8_expect_error(run_check(&api), "four 503 answers");
    assert!(error.contains("HTTP 503"), "{error}");
    assert_eq!(api.count(), 4, "the first request and three retries");

    let api = RangeServer::new(vec![
        Scripted::status(503).with_headers(vec![("Retry-After", "5".into())]),
        json(serde_json::json!({"data": {"exactMatches": []}})),
    ]);
    // Five seconds: without Retry-After the wait is 500 ms, and the pacer
    // shared with the other tests cannot add three and a half seconds.
    let started = std::time::Instant::now();
    let (rows, skipped, _) = run_check(&api).unwrap();
    assert!(rows.is_empty());
    assert!(!skipped);
    assert!(
        started.elapsed() >= Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(api.count(), 2);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_uncached_requests_are_paced() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let first_bytes = b"paced first".as_slice();
    let second_bytes = b"paced second".as_slice();
    fs::write(directory.join("a.jar"), first_bytes).unwrap();
    fs::write(directory.join("b.jar"), second_bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let first = c8_fingerprint_of(
        curseforge_file(10000, "a.jar", 1, &cdn, first_bytes),
        first_bytes,
    );
    let mut second = c8_fingerprint_of(
        curseforge_file(10001, "b.jar", 1, &cdn, second_bytes),
        second_bytes,
    );
    second["modId"] = serde_json::json!(789);
    let current_page = curseforge_file(10000, "a.jar", 1, &cdn, first_bytes);
    let projects = serde_json::json!({"data": [
        {"id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": []},
        {"id": 789, "gameId": 432, "name": "Other", "slug": "other", "summary": "Other",
            "classId": 6, "downloadCount": 0.0, "authors": []},
    ]});
    // Fingerprints, the project batch, then one file page per mod.
    let api = RangeServer::new(vec![
        json(serde_json::json!({"data": {"exactMatches": [
            {"id": 456, "file": first},
            {"id": 789, "file": second},
        ]}})),
        json(projects),
        json(serde_json::json!({"data": [current_page]})),
        json(serde_json::json!({"data": []})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let started = std::time::Instant::now();
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    let elapsed = started.elapsed();
    assert!(!skipped);
    assert!(rows.is_empty());
    assert_eq!(api.count(), 4, "four uncached requests");
    assert!(
        elapsed >= Duration::from_millis(750),
        "four requests must be paced over at least 750 ms: {elapsed:?}"
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_modrinth_identified_files_are_skipped_by_curseforge() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"modrinth identified local file".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let version = modrinth_version("identified", 1, &cdn, bytes);
    let hash = format!("{:x}", sha2::Sha512::digest(bytes));
    let mut by_hash = serde_json::Map::new();
    by_hash.insert(hash, version.clone());
    let api = RangeServer::new(vec![
        json(serde_json::Value::Object(by_hash)),
        json(serde_json::json!([version])),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, identified, modrinth_error) = runtime
        .block_on(resource_transactions::updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        ))
        .unwrap();
    assert!(rows.is_empty() && modrinth_error.is_none());
    assert_eq!(
        identified,
        ["a.jar".to_owned()].into_iter().collect::<HashSet<_>>()
    );
    assert_eq!(
        api.header(0, ":path").as_deref(),
        Some("/version_files"),
        "Modrinth identifies the local SHA-512"
    );
    assert_eq!(api.count(), 2);
    drop(endpoints);

    let curseforge = RangeServer::new(vec![Scripted::status(403)]);
    let _endpoints = Endpoints::set(&state, &curseforge, &cdn);
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &identified,
        ))
        .unwrap();
    assert!(rows.is_empty());
    assert!(!skipped);
    assert_eq!(
        curseforge.count(),
        0,
        "a file Modrinth identified is never sent to CurseForge"
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_cancel_drops_a_stalled_curseforge_request_at_once() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"stalled request fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(curseforge_file(11000, "a.jar", 1, &cdn, bytes), bytes);
    let runtime = c8_runtime();
    // The check stalls at each of its requests in turn: (answers, requests seen).
    for (label, script, stalled_at) in [
        ("the fingerprint request", vec![Scripted::silent()], 1),
        (
            "a retry wait",
            vec![
                Scripted::status(503).with_headers(vec![("Retry-After", "10".into())]),
                Scripted::silent(),
            ],
            1,
        ),
        ("the project batch", vec![c8_fingerprint_answer(current.clone()), Scripted::silent()], 2),
        (
            "a file page",
            vec![c8_fingerprint_answer(current.clone()), c8_project_list(), Scripted::silent()],
            3,
        ),
    ] {
        let api = RangeServer::new(script);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.begin("resource-check", "fabric-test", "检查资源更新").unwrap();
        let skip = HashSet::new();
        // Timed from the cancel: other tests share the process-wide pacer.
        let (result, cancelled) = runtime.block_on(async {
            let check = crate::curseforge_updates::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &skip,
            );
            let cancel = async {
                // A build that stops before the stall fails below instead of hanging here
                // (the pacer is shared with every other test, so reaching it can be slow).
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while api.count() < stalled_at && std::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                state.control.cancel(&task);
                std::time::Instant::now()
            };
            futures_util::future::join(check, cancel).await
        });
        let elapsed = cancelled.elapsed();
        assert_eq!(result.map(|_| ()).unwrap_err(), CANCELLED, "{label}");
        assert!(elapsed < Duration::from_secs(2), "{label}: the cancel waited {elapsed:?}");
        assert_eq!(api.count(), stalled_at, "{label}: nothing is sent after the cancel");
        state.control.finish(&task, Some(CANCELLED));
        drop(endpoints);
    }

    // Updating one file stalls at the project request, then at the download.
    let stalled_cdn = RangeServer::new(vec![Scripted::silent()]);
    let new_file = curseforge_file(11001, "a-new.jar", 2, &stalled_cdn, b"stalled new file".as_slice());
    for (label, script, cdn) in [
        ("the project request", vec![c8_fingerprint_answer(current.clone()), Scripted::silent()], &cdn),
        (
            "the file download",
            vec![
                c8_fingerprint_answer(current.clone()),
                curseforge_project(),
                json(serde_json::json!({"data": new_file})),
            ],
            &stalled_cdn,
        ),
    ] {
        let api = RangeServer::new(script);
        let endpoints = Endpoints::set(&state, &api, cdn);
        let before = c8_snapshot(&directory);
        let task = state.control.begin("resource-update", "a.jar", "更新资源及必需前置").unwrap();
        let (result, cancelled) = runtime.block_on(async {
            let update = crate::curseforge_updates::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "a.jar",
                11001,
                None,
            );
            let cancel = async {
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while (api.count() < 2 || (std::ptr::eq(cdn, &stalled_cdn) && cdn.count() == 0))
                    && std::time::Instant::now() < deadline
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                state.control.cancel(&task);
                std::time::Instant::now()
            };
            futures_util::future::join(update, cancel).await
        });
        let error = c8_expect_error(result, label);
        assert_eq!(error.code, "download.cancelled", "{label}: {error:?}");
        assert!(cancelled.elapsed() < Duration::from_secs(2), "{label}: {:?}", cancelled.elapsed());
        assert_eq!(c8_snapshot(&directory), before, "{label}");
        assert!(journals(&state).is_empty(), "{label}");
        state.control.finish(&task, Some(CANCELLED));
        drop(endpoints);
    }
    assert_eq!(stalled_cdn.count(), 1, "the download was reached once");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_retry_waits_until_an_http_date_retry_after() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("a.jar"), b"dated retry fixture").unwrap();
    let cdn = RangeServer::new(Vec::new());
    // Timed from before the date is made; the date is more than four whole
    // seconds ahead once its seconds are cut off. Without the date the wait
    // is 500 ms, and the shared pacer cannot add three and a half seconds.
    let started = std::time::Instant::now();
    let date = (chrono::Utc::now() + chrono::Duration::seconds(5))
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let api = RangeServer::new(vec![
        Scripted::status(503).with_headers(vec![("Retry-After", date.clone())]),
        json(serde_json::json!({"data": {"exactMatches": []}})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(rows.is_empty() && !skipped);
    assert_eq!(api.count(), 2);
    assert!(
        started.elapsed() >= Duration::from_secs(4),
        "Retry-After {date} was not honoured: {:?}",
        started.elapsed()
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_removed_project_or_file_list_skips_only_that_file() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let local = |name: &str, mod_id: u64, file_id: u64| {
        let bytes = format!("{name} removed project fixture").into_bytes();
        fs::write(directory.join(name), &bytes).unwrap();
        let mut file = c8_fingerprint_of(curseforge_file(file_id, name, 1, &cdn, &bytes), &bytes);
        file["modId"] = serde_json::json!(mod_id);
        file
    };
    // a.jar: its file list is gone (404); b.jar: CurseForge no longer returns
    // its project; c.jar: a normal update.
    let a = local("a.jar", 456, 12000);
    let b = local("b.jar", 789, 12100);
    let c = local("c.jar", 321, 12200);
    let fingerprints = json(serde_json::json!({"data": {"exactMatches": [
        {"id": 456, "file": a}, {"id": 789, "file": b}, {"id": 321, "file": c},
    ]}}));
    let project = |id: u64| serde_json::json!({
        "id": id, "gameId": 432, "name": format!("Fixture {id}"), "slug": "fixture", "summary": "Fixture",
        "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
    });
    let mut release = curseforge_file(12201, "c-new.jar", 2, &cdn, b"c release".as_slice());
    release["modId"] = serde_json::json!(321);
    release["releaseType"] = serde_json::json!(1);
    let api = RangeServer::new(vec![
        fingerprints,
        json(serde_json::json!({"data": [project(456), project(321)]})),
        Scripted::status(404),
        json(serde_json::json!({"data": [release]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(!skipped);
    assert_eq!(rows.len(), 1, "only c.jar has an update");
    assert_eq!(rows[0].file_name, "c.jar");
    assert_eq!(rows[0].new_file_id, Some(12201));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"), "one batch for all three projects");
    assert!(api.header(2, ":path").is_some_and(|path| path.starts_with("/mods/456/files")));
    assert!(api.header(3, ":path").is_some_and(|path| path.starts_with("/mods/321/files")));
    assert_eq!(api.count(), 4, "no request for the project CurseForge did not return");
    drop(endpoints);

    // A service failure is not one file's problem: the CurseForge part fails.
    fs::remove_file(directory.join("b.jar")).unwrap();
    fs::remove_file(directory.join("c.jar")).unwrap();
    let a = local("a.jar", 456, 12000);
    let mut answers = vec![
        json(serde_json::json!({"data": {"exactMatches": [{"id": 456, "file": a}]}})),
        json(serde_json::json!({"data": [project(456)]})),
    ];
    answers.extend((0..4).map(|_| Scripted::status(500)));
    let api = RangeServer::new(answers);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = c8_expect_error(
        runtime.block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        )),
        "a file list that keeps failing",
    );
    assert!(error.contains("HTTP 500"), "{error}");
    assert_eq!(api.count(), 6);
    drop(_endpoints);

    // A 404 for the whole project batch skips those projects, it does not end the check.
    let a = local("a.jar", 456, 12000);
    let api = RangeServer::new(vec![
        json(serde_json::json!({"data": {"exactMatches": [{"id": 456, "file": a}]}})),
        Scripted::status(404),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, skipped, _) = runtime
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert!(rows.is_empty() && !skipped);
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"));
    assert_eq!(api.count(), 2);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_a_download_address_off_the_cdn_makes_a_manual_row() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = b"off cdn fixture".as_slice();
    fs::write(directory.join("a.jar"), bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let current = c8_fingerprint_of(curseforge_file(13000, "a.jar", 1, &cdn, bytes), bytes);
    let mut newest = curseforge_file(13001, "a-new.jar", 2, &cdn, b"off cdn release".as_slice());
    newest["releaseType"] = serde_json::json!(1);
    newest["downloadUrl"] = serde_json::json!("https://files.example.invalid/a-new.jar");
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current.clone()),
        c8_project_list(),
        json(serde_json::json!({"data": [current, newest]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let (rows, _, _) = c8_runtime()
        .block_on(crate::curseforge_updates::curseforge_updates(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            &HashSet::new(),
        ))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].manual_only, "a download the launcher would refuse is offered as a manual download");
    assert_eq!(rows[0].project_url.as_deref(), Some("https://www.curseforge.com/projects/456"));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_updating_a_file_that_is_gone_asks_nothing() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let api = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = c8_expect_error(
        c8_runtime().block_on(crate::curseforge_updates::update_one(
            &state,
            &directory,
            "1.21.1",
            Some("fabric"),
            Some("fabric"),
            ResourceKind::Mod,
            "mod",
            "gone.jar",
            14001,
            None,
        )),
        "an update of a file that was moved away",
    );
    assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("待更新资源不存在")), "{error:?}");
    assert_eq!(api.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c8_reselecting_the_installed_file_installs_missing_dependencies_and_skips_when_none() {
    // 1) A dependency-free file already installed still short-circuits with 2 API calls.
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = c8_jar("example", "1");
    fs::write(directory.join("example-1.jar"), &bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let plain_file = curseforge_file(15000, "example-1.jar", 2, &cdn, &bytes);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": plain_file})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(15000));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert!(installed.update_id.is_none());
    assert!(installed.already_installed);
    assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
    assert_eq!(api.count(), 2, "a dependency-free file already there makes no extra lookups");
    drop((endpoints, api, cdn));

    // 2) Re-installing a present root whose required dependency is missing
    // installs the missing dependency in one transaction without re-downloading the root.
    let dep_bytes = b"missing required dependency".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(dep_bytes, "\"d\"")]);
    let mut file = curseforge_file(15001, "example-1.jar", 2, &cdn, &bytes);
    file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let root_fp = c8_fingerprint_of(file.clone(), &bytes);
    let dep = curseforge_dependency_file(
        15002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file})),
        curseforge_fingerprint_answer(456, root_fp),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(15001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert!(installed.update_id.is_some());
    assert!(!installed.already_installed);
    assert_eq!(installed.dependency_count, 1);
    assert_eq!(cdn.count(), 1, "only the missing dependency is downloaded; the root is reused");
    assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), bytes);
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    let found = journals(&state);
    assert_eq!(found.len(), 1);
    let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
    assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
    drop(state);
    cleanup_fixture(root);
}

/// Windows and macOS folders ignore case: `New.jar` is the selected `new.jar`.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn c8_a_file_whose_name_differs_only_in_case_is_the_selected_file() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let bytes = c8_jar("example", "1");
    fs::write(directory.join("New.jar"), &bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let file = curseforge_file(16001, "new.jar", 2, &cdn, &bytes);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "mod".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(16001),
            resource_version_id: None,
        },
    };
    let install = |file: &serde_json::Value| {
        let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": file}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        run(&state, &task, request.clone()).unwrap().installed().unwrap()
    };
    let installed = install(&file);
    assert!(installed.update_id.is_none(), "{:?}", installed.warning);
    assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
    assert_eq!(fs::read(directory.join("New.jar")).unwrap(), bytes);
    assert!(journals(&state).is_empty());

    // With another enabled copy, only that copy moves aside; New.jar stays.
    let copy = c8_jar("example", "2");
    fs::write(directory.join("example-2.jar"), &copy).unwrap();
    let installed = install(&file);
    assert!(installed.update_id.is_some());
    let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["New.jar"], "the selected file stays and the copy is set aside");
    assert_eq!(fs::read(directory.join("New.jar")).unwrap(), bytes);
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

// ---- CurseForge required dependencies ---------------------------------------

#[test]
fn c9_curseforge_required_dependency_is_installed_in_the_same_transaction() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"curseforge main mod".as_slice();
    let dep_bytes = b"curseforge required dependency".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(dep_bytes, "\"d\""),
    ]);
    let mut main = curseforge_file(20001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let dep = curseforge_dependency_file(
        20002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(20001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let (updates, snapshots) = std::sync::mpsc::channel();
    state.control.set_emitter(move |snapshot| {
        updates.send(serde_json::to_value(snapshot).unwrap()["tasks"][0].clone()).unwrap();
    });
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    state.control.unbind_events();
    let total = (main_bytes.len() + dep_bytes.len()) as u64;
    let rows: Vec<_> = snapshots.iter().skip_while(|row| row["stage"] != "resource-download").collect();
    assert_eq!(rows.first().unwrap()["bytesCompleted"], 0);
    assert_eq!(rows.last().unwrap()["bytesCompleted"], total);
    assert!(rows.iter().all(|row| row["total"] == 2 && row["bytesTotal"] == total));
    assert!(rows.iter().any(|row| row["completed"] == 1 && row["bytesCompleted"] == main_bytes.len()));
    assert!(rows.windows(2).all(|w| w[0]["bytesCompleted"].as_u64() <= w[1]["bytesCompleted"].as_u64()));
    assert_eq!(installed.file_name, "main.jar");
    assert!(installed.update_id.is_some());
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("1 个必需前置")),
        "{:?}",
        installed.warning
    );
    assert_eq!(fs::read(mods(&state).join("main.jar")).unwrap(), main_bytes);
    assert_eq!(
        fs::read(mods(&state).join("dependency.jar")).unwrap(),
        dep_bytes
    );
    assert_eq!(cdn.count(), 2, "the main file and its dependency are downloaded");
    let found = journals(&state);
    assert_eq!(found.len(), 1, "{found:?}");
    let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
    assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
    assert_eq!(task_row(&state, &task).status, "completed");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_two_level_required_dependency_chain_is_installed() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"chain main".as_slice();
    let first_bytes = b"chain first dependency".as_slice();
    let second_bytes = b"chain second dependency".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(first_bytes, "\"f\""),
        Scripted::ok(second_bytes, "\"s\""),
    ]);
    let mut main = curseforge_file(21001, "main.jar", 3, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let first = curseforge_dependency_file(
        21002,
        789,
        "first.jar",
        2,
        &cdn,
        first_bytes,
        serde_json::json!([curseforge_dependency(790, 3)]),
    );
    let second = curseforge_dependency_file(
        21003,
        790,
        "second.jar",
        1,
        &cdn,
        second_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "First"),
        json(serde_json::json!({"data": [first]})),
        curseforge_project_for(790, "Second"),
        json(serde_json::json!({"data": [second]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(21001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("2 个必需前置")),
        "{:?}",
        installed.warning
    );
    for (name, bytes) in [
        ("main.jar", main_bytes),
        ("first.jar", first_bytes),
        ("second.jar", second_bytes),
    ] {
        assert_eq!(fs::read(mods(&state).join(name)).unwrap(), bytes, "{name}");
    }
    let found = journals(&state);
    assert_eq!(found.len(), 1, "{found:?}");
    let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
    assert_eq!(
        journal["projects"],
        serde_json::json!(["cf:456", "cf:789", "cf:790"])
    );
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_dependency_cycle_writes_nothing() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"cycle main".as_slice();
    let dep_bytes = b"cycle dependency".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(22001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let dep = curseforge_dependency_file(
        22002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([curseforge_dependency(456, 3)]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(22001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyCycle", "{error:?}");
    assert!(
        error.detail.as_deref().is_some_and(|detail| detail.contains("循环依赖")),
        "{error:?}"
    );
    assert!(
        error.params["project"] == "Fixture" || error.params["project"] == "Dependency",
        "{error:?}"
    );
    assert_eq!(cdn.count(), 0, "a cycle is refused before any download");
    assert!(!mods(&state).exists(), "the live folder is not created");
    assert!(journals(&state).is_empty());
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_already_installed_dependency_is_skipped() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let dep_bytes = b"already installed dependency".as_slice();
    fs::write(directory.join("dependency.jar"), dep_bytes).unwrap();
    let main_bytes = b"main with installed dependency".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(main_bytes, "\"m\"")]);
    let mut main = curseforge_file(23001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let dep = c8_fingerprint_of(
        curseforge_dependency_file(
            23002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        ),
        dep_bytes,
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_fingerprint_answer(789, dep),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(23001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "main.jar");
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    assert_eq!(cdn.count(), 1, "the installed dependency is not downloaded again");
    assert_eq!(api.count(), 3);
    assert!(
        api.header(2, ":path").as_deref() == Some("/fingerprints/432"),
        "{:?}",
        api.header(2, ":path")
    );
    assert!(
        !(0..api.count()).any(|index| api
            .header(index, ":path")
            .is_some_and(|path| path.starts_with("/mods/789"))),
        "a dependency already installed is not looked up"
    );
    let journal: serde_json::Value =
        serde_json::from_str(&journals(&state)[0]).unwrap();
    assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_optional_dependency_is_never_installed() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"optional dependency main".as_slice();
    let dep_bytes = b"required dependency".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(dep_bytes, "\"d\""),
    ]);
    let mut main = curseforge_file(24001, "main.jar", 3, &cdn, main_bytes);
    // Relation types: 1 EmbeddedLibrary, 2 OptionalDependency, 3 RequiredDependency,
    // 4 Tool, 6 Include. Only 3 may be resolved and installed.
    main["dependencies"] = serde_json::json!([
        curseforge_dependency(789, 3),
        curseforge_dependency(790, 2),
        curseforge_dependency(791, 1),
        curseforge_dependency(792, 4),
        curseforge_dependency(793, 6),
    ]);
    let dep = curseforge_dependency_file(
        24002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Required"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(24001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.dependency_count, 1);
    assert_eq!(fs::read(mods(&state).join("dependency.jar")).unwrap(), dep_bytes);
    for skipped in [790, 791, 792, 793] {
        let prefix = format!("/mods/{skipped}");
        assert!(
            !(0..api.count()).any(|index| api
                .header(index, ":path")
                .is_some_and(|path| path.starts_with(&prefix))),
            "non-required relation project {skipped} must never be resolved"
        );
    }
    assert_eq!(cdn.count(), 2);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_dependency_prefers_a_release_over_a_newer_beta() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"release preference main".as_slice();
    let release_bytes = b"older release dependency".as_slice();
    let beta_bytes = b"newer beta dependency".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(release_bytes, "\"r\""),
    ]);
    let mut main = curseforge_file(24501, "main.jar", 3, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let mut beta = curseforge_dependency_file(
        24502,
        789,
        "dependency-beta.jar",
        3,
        &cdn,
        beta_bytes,
        serde_json::json!([]),
    );
    beta["releaseType"] = serde_json::json!(2);
    let release = curseforge_dependency_file(
        24503,
        789,
        "dependency-release.jar",
        1,
        &cdn,
        release_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [beta, release]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(24501));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(
        fs::read(mods(&state).join("dependency-release.jar")).unwrap(),
        release_bytes,
        "a release wins even when a newer beta is listed first"
    );
    assert!(!mods(&state).join("dependency-beta.jar").exists());
    assert_eq!(cdn.count(), 2);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_incompatible_project_refuses_before_writing() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let incompatible_bytes = b"enabled incompatible project".as_slice();
    fs::write(directory.join("incompatible.jar"), incompatible_bytes).unwrap();
    let main_bytes = b"main with incompatible dependency".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(25001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(999, 5)]);
    let incompatible = c8_fingerprint_of(
        curseforge_dependency_file(
            25002,
            999,
            "incompatible.jar",
            1,
            &cdn,
            incompatible_bytes,
            serde_json::json!([]),
        ),
        incompatible_bytes,
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main.clone()})),
        curseforge_fingerprint_answer(999, incompatible.clone()),
        curseforge_project_for(999, "Incompatible Mod"),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(25001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request.clone()).err().unwrap();
    assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
    assert_eq!(
        error.params["project"],
        "Incompatible Mod (incompatible.jar)",
        "incompatible refusal must name the project, not a raw id"
    );
    assert_eq!(cdn.count(), 0);
    assert_eq!(
        fs::read(directory.join("incompatible.jar")).unwrap(),
        incompatible_bytes
    );
    assert!(!directory.join("main.jar").exists());
    assert!(journals(&state).is_empty());
    drop((endpoints, api));

    // Even when the project lookup returns 404, fall back to the local filename (not bare id).
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_fingerprint_answer(999, incompatible),
        Scripted::status(404),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
    assert_eq!(error.params["project"], "incompatible.jar");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_restricted_dependency_stops_with_manual_download() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"main with restricted dependency".as_slice();
    let dep_bytes = b"restricted dependency".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(26001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let mut dep = curseforge_dependency_file(
        26002,
        789,
        "dependency-1.2.3.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    dep.as_object_mut().unwrap().remove("downloadUrl");
    let dep_project = json(serde_json::json!({"data": {
        "id": 789, "gameId": 432, "name": "Restricted Dependency", "slug": "restricted-dep",
        "summary": "Restricted", "classId": 6, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": false,
        "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/restricted-dep"}
    }}));
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        dep_project,
        json(serde_json::json!({"data": [dep]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(26001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
    assert_eq!(error.params["name"], "Restricted Dependency");
    assert_eq!(error.params["file"], "dependency-1.2.3.jar");
    assert_eq!(error.params["folder"], "mods");
    assert_eq!(
        error.params["url"],
        "https://www.curseforge.com/minecraft/mc-mods/restricted-dep"
    );
    assert_eq!(cdn.count(), 0);
    assert!(!mods(&state).exists());
    assert!(journals(&state).is_empty());
    drop((endpoints, api));

    // Same-class resource-pack dependency reports folder = "resourcepacks" and
    // rejects an untrusted websiteUrl (bare curseforge.com without www.).
    let pack_main_bytes = b"pack main".as_slice();
    let pack_dep_bytes = b"pack restricted dep".as_slice();
    let mut pack_main = curseforge_file(26101, "pack-main.zip", 2, &cdn, pack_main_bytes);
    pack_main["gameVersions"] = serde_json::json!(["1.21.1"]);
    pack_main["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
    let mut pack_dep = curseforge_dependency_file(
        26102,
        790,
        "pack-dep-2.0.zip",
        1,
        &cdn,
        pack_dep_bytes,
        serde_json::json!([]),
    );
    pack_dep["gameVersions"] = serde_json::json!(["1.21.1"]);
    pack_dep.as_object_mut().unwrap().remove("downloadUrl");
    let pack_root_project = json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Pack Root", "slug": "pack-root",
        "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let pack_dep_project = json(serde_json::json!({"data": {
        "id": 790, "gameId": 432, "name": "Restricted Pack Dep", "slug": "pack-dep",
        "summary": "Pack Dep", "classId": 12, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": false,
        "links": {"websiteUrl": "https://curseforge.com/minecraft/texture-packs/pack-dep"}
    }}));
    let api = RangeServer::new(vec![
        pack_root_project,
        json(serde_json::json!({"data": pack_main})),
        pack_dep_project,
        json(serde_json::json!({"data": [pack_dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "resourcepack".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(26101),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
    assert_eq!(error.params["name"], "Restricted Pack Dep");
    assert_eq!(error.params["file"], "pack-dep-2.0.zip");
    assert_eq!(error.params["folder"], "resourcepacks");
    assert_eq!(
        error.params["url"],
        "https://www.curseforge.com/projects/790",
        "only https://www.curseforge.com links are trusted"
    );
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_failing_dependency_download_rolls_back_the_main_file() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"main downloaded before the failing dependency".as_slice();
    let dep_bytes = b"dependency that cannot be downloaded".as_slice();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::status(404),
    ]);
    let mut main = curseforge_file(27001, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let dep = curseforge_dependency_file(
        27002,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Failing Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(27001));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("HTTP 404")),
        "{error:?}"
    );
    assert_eq!(cdn.count(), 2, "the main file was attempted before the dependency failed");
    assert!(!mods(&state).join("main.jar").exists(), "the main file is rolled back");
    assert!(!mods(&state).join("dependency.jar").exists());
    assert!(journals(&state).is_empty(), "no journal for a discarded stage");
    assert_eq!(task_row(&state, &task).status, "failed");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_cross_category_resourcepack_installs_when_required_mod_is_enabled() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let mods_dir = mods(&state);
    let packs_dir = resource_target(&state, "fabric-test", None, ResourceKind::ResourcePack)
        .unwrap()
        .directory;
    fs::create_dir_all(&mods_dir).unwrap();
    let emf_bytes = b"entity model features mod jar".as_slice();
    fs::write(mods_dir.join("emf.jar"), emf_bytes).unwrap();
    let pack_bytes = b"fresh animations resource pack zip".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(pack_bytes, "\"p\"")]);
    let pack_project = json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fresh Animations", "slug": "fresh-animations",
        "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let mut pack_file = curseforge_file(29001, "fresh-animations.zip", 2, &cdn, pack_bytes);
    pack_file["gameVersions"] = serde_json::json!(["1.21.1"]);
    pack_file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let emf_file = c8_fingerprint_of(
        curseforge_dependency_file(
            29002,
            789,
            "emf.jar",
            1,
            &cdn,
            emf_bytes,
            serde_json::json!([]),
        ),
        emf_bytes,
    );
    let api = RangeServer::new(vec![
        pack_project,
        json(serde_json::json!({"data": pack_file})),
        curseforge_project_for(789, "Entity Model Features"),
        curseforge_fingerprint_answer(789, emf_file),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "resourcepack".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(29001),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "fresh-animations.zip");
    assert!(installed.update_id.is_some());
    assert_eq!(fs::read(packs_dir.join("fresh-animations.zip")).unwrap(), pack_bytes);
    assert!(
        !packs_dir.join("emf.jar").exists(),
        "cross-category mod dependency must never be written into resourcepacks/"
    );
    assert_eq!(fs::read(mods_dir.join("emf.jar")).unwrap(), emf_bytes);
    assert_eq!(cdn.count(), 1);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn a_curseforge_shader_refuses_an_incompatible_mod_that_is_enabled() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let mods_dir = mods(&state);
    let shaders_dir = resource_target(&state, "fabric-test", None, ResourceKind::Shader)
        .unwrap()
        .directory;
    fs::create_dir_all(&mods_dir).unwrap();
    let mod_bytes = b"enabled mod the shader conflicts with".as_slice();
    fs::write(mods_dir.join("incompatible.jar"), mod_bytes).unwrap();
    let shader_bytes = b"shader pack zip".as_slice();
    let cdn = RangeServer::new(vec![Scripted::ok(shader_bytes, "\"s\"")]);
    let shader_project = json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Shader", "slug": "shader",
        "summary": "Shader", "classId": 6552, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let mut shader_file = curseforge_file(29051, "shader.zip", 2, &cdn, shader_bytes);
    shader_file["gameVersions"] = serde_json::json!(["1.21.1"]);
    shader_file["dependencies"] = serde_json::json!([curseforge_dependency(999, 5)]);
    let mod_file = c8_fingerprint_of(
        curseforge_dependency_file(29052, 999, "incompatible.jar", 1, &cdn, mod_bytes, serde_json::json!([])),
        mod_bytes,
    );
    let api = RangeServer::new(vec![
        shader_project,
        json(serde_json::json!({"data": shader_file})),
        curseforge_fingerprint_answer(999, mod_file),
        curseforge_project_for(999, "Incompatible Mod"),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "shader".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(29051),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
    assert_eq!(error.params["project"], "Incompatible Mod (incompatible.jar)");
    assert_eq!(cdn.count(), 0);
    assert!(!shaders_dir.join("shader.zip").exists());
    assert_eq!(fs::read(mods_dir.join("incompatible.jar")).unwrap(), mod_bytes);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_cross_category_dependency_refuses_when_missing_or_disabled() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let mods_dir = mods(&state);
    let packs_dir = resource_target(&state, "fabric-test", None, ResourceKind::ResourcePack)
        .unwrap()
        .directory;
    let shaders_dir = resource_target(&state, "fabric-test", None, ResourceKind::Shader)
        .unwrap()
        .directory;
    let cdn = RangeServer::new(Vec::new());
    let pack_bytes = b"fresh animations zip".as_slice();
    let pack_project = json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Fresh Animations", "slug": "fresh-animations",
        "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let mut pack_file = curseforge_file(29101, "fresh-animations.zip", 2, &cdn, pack_bytes);
    pack_file["gameVersions"] = serde_json::json!(["1.21.1"]);
    pack_file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);

    // 1) Required mod completely missing -> coded resource.dependencyInstallFirst before staging.
    let api = RangeServer::new(vec![
        pack_project.clone(),
        json(serde_json::json!({"data": pack_file.clone()})),
        curseforge_project_for(789, "Entity Model Features"),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "resourcepack".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(29101),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request.clone()).err().unwrap();
    assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
    assert_eq!(error.params["name"], "Entity Model Features");
    assert_eq!(cdn.count(), 0);
    assert!(!packs_dir.exists());
    drop((endpoints, api));

    // 2) Required mod exists only as .jar.disabled -> disabled files do NOT count!
    fs::create_dir_all(&mods_dir).unwrap();
    fs::write(mods_dir.join("emf.jar.disabled"), b"disabled emf").unwrap();
    let api = RangeServer::new(vec![
        pack_project,
        json(serde_json::json!({"data": pack_file})),
        curseforge_project_for(789, "Entity Model Features"),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
    assert_eq!(error.params["name"], "Entity Model Features");
    assert_eq!(cdn.count(), 0);
    assert!(!packs_dir.exists());
    drop((endpoints, api));

    // 3) Shader requiring a missing mod -> same coded refusal before staging.
    let shader_bytes = b"shader pack zip".as_slice();
    let shader_project = json(serde_json::json!({"data": {
        "id": 456, "gameId": 432, "name": "Complementary", "slug": "complementary",
        "summary": "Shader", "classId": 6552, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let mut shader_file = curseforge_file(29102, "complementary.zip", 2, &cdn, shader_bytes);
    shader_file["gameVersions"] = serde_json::json!(["1.21.1"]);
    shader_file["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
    let api = RangeServer::new(vec![
        shader_project,
        json(serde_json::json!({"data": shader_file})),
        curseforge_project_for(790, "Iris Shaders"),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let shader_request = ResourceRequest {
        source: ResourceSource::Curseforge,
        project_id: "456".into(),
        resource_type: "shader".into(),
        target: ReservedTarget::Existing {
            version_id: "fabric-test".into(),
            instance_id: None,
            file_id: Some(29102),
            resource_version_id: None,
        },
    };
    let task = state.control.reserve_resource(shader_request.clone()).unwrap();
    let error = run(&state, &task, shader_request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
    assert_eq!(error.params["name"], "Iris Shaders");
    assert_eq!(cdn.count(), 0);
    assert!(!shaders_dir.exists());
    drop(state);
    cleanup_fixture(root);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn c9_curseforge_case_only_name_root_with_installed_dependency_sets_aside_duplicate() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let root_bytes = c8_jar("example", "1");
    let dep_bytes = c8_jar("depmod", "1");
    fs::write(directory.join("New.jar"), &root_bytes).unwrap();
    fs::write(directory.join("dependency.jar"), &dep_bytes).unwrap();
    let cdn = RangeServer::new(Vec::new());
    let mut file = curseforge_file(16101, "new.jar", 2, &cdn, &root_bytes);
    file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let root_fp = c8_fingerprint_of(file.clone(), &root_bytes);
    let dep_fp = c8_fingerprint_of(
        curseforge_dependency_file(
            16102,
            789,
            "dependency.jar",
            1,
            &cdn,
            &dep_bytes,
            serde_json::json!([]),
        ),
        &dep_bytes,
    );
    let request = curseforge_existing_request("456", Some(16101));

    // 1) Root + dependency already present and no duplicate copy -> no journal, already installed.
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file.clone()})),
        json(serde_json::json!({
            "data": {"exactMatches": [
                {"id": 456, "file": root_fp.clone()},
                {"id": 789, "file": dep_fp.clone()},
            ]}
        })),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request.clone()).unwrap().installed().unwrap();
    assert!(installed.update_id.is_none());
    assert!(installed.already_installed);
    assert!(journals(&state).is_empty());
    assert_eq!(cdn.count(), 0);
    drop((endpoints, api));

    // 2) Add another enabled copy of the same mod (also CurseForge-identified as another file
    // of project 456): root is NEVER marked keep, goes through download(SetAside), moves
    // example-2.jar aside, and keeps both New.jar and dependency.jar with 0 CDN calls.
    let copy_bytes = c8_jar("example", "2");
    fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
    let old_copy_fp = c8_fingerprint_of(
        curseforge_file(16100, "example-2.jar", 1, &cdn, &copy_bytes),
        &copy_bytes,
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": file})),
        json(serde_json::json!({
            "data": {"exactMatches": [
                {"id": 456, "file": old_copy_fp},
                {"id": 456, "file": root_fp},
                {"id": 789, "file": dep_fp},
            ]}
        })),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert!(installed.update_id.is_some());
    assert_eq!(
        installed.changed_count, 0,
        "reusing the root unchanged while only moving a duplicate aside writes 0 files"
    );
    assert!(
        installed
            .warning
            .as_deref()
            .is_some_and(|warning| warning.contains("example-2.jar")),
        "{:?}",
        installed.warning
    );
    let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["New.jar", "dependency.jar"]);
    assert_eq!(fs::read(directory.join("New.jar")).unwrap(), root_bytes);
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_disabled_dependency_is_installed_and_disabled_incompatible_is_ignored() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let dep_bytes = b"disabled required dependency bytes".as_slice();
    let incompatible_bytes = b"disabled incompatible mod bytes".as_slice();
    let main_bytes = b"main with disabled dep and disabled incompatible".as_slice();
    // Both exist only as .jar.disabled!
    fs::write(directory.join("dependency.jar.disabled"), dep_bytes).unwrap();
    fs::write(directory.join("incompatible.jar.disabled"), incompatible_bytes).unwrap();
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(dep_bytes, "\"d\""),
    ]);
    let mut main = curseforge_file(29201, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([
        curseforge_dependency(789, 3),
        curseforge_dependency(999, 5),
    ]);
    let dep = curseforge_dependency_file(
        29202,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    // Because all local files are disabled, installed_dependencies skips fingerprinting them
    // (0 fingerprint calls) and resolves 789 from the API while ignoring disabled 999.
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29201));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(api.count(), 4, "a disabled conflict needs no metadata lookup");
    assert_eq!(installed.file_name, "main.jar");
    assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    assert_eq!(cdn.count(), 2);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_unavailable_dependency_returns_coded_error_naming_project() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"main with unavailable dep".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(29301, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Forge Only Library"),
        json(serde_json::json!({"data": []})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29301));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyUnavailable", "{error:?}");
    assert_eq!(error.params["name"], "Forge Only Library");
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_many_required_dependencies_stop_before_fetching() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"bundle mod with 80 required deps".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(29401, "bundle.jar", 2, &cdn, main_bytes);
    let deps: Vec<_> = (1000..1080)
        .map(|id| curseforge_dependency(id, 3))
        .collect();
    main["dependencies"] = serde_json::json!(deps);
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29401));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyLimit", "{error:?}");
    assert_eq!(
        api.count(),
        2,
        "64-project cap must refuse before fetching any of the 80 dependencies"
    );
    assert_eq!(cdn.count(), 0);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_dependency_download_reports_byte_progress_mid_transfer() {
    // 1) One-go path (< 1 MiB): cut mid-stream and verify intermediate byte progress was recorded.
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"small main".as_slice();
    let small_dep_bytes: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
    let cut = 64 * 1024;
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(&small_dep_bytes, "\"s\"").cut(cut),
    ]);
    let mut main = curseforge_file(29501, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let small_dep = curseforge_dependency_file(
        29502,
        789,
        "small-dep.jar",
        1,
        &cdn,
        &small_dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(789, "Small Dep"),
        json(serde_json::json!({"data": [small_dep]})),
    ]);
    let endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29501));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    assert!(run(&state, &task, request).is_err());
    let row = task_row(&state, &task);
    assert!(
        row.bytes_completed > 0 && row.bytes_completed < small_dep_bytes.len() as u64,
        "expected mid-transfer byte progress on one-go download, got {}/{}",
        row.bytes_completed,
        row.bytes_total
    );
    assert_eq!(row.bytes_total, (main_bytes.len() + small_dep_bytes.len()) as u64);
    assert_eq!((row.completed, row.total), (1, 2));
    assert!(row.bytes_completed > main_bytes.len() as u64);
    drop((endpoints, api, cdn));

    // 2) Resumable part path (>= 1 MiB): cut mid-stream and verify Reporting emitted byte progress.
    let big_dep_bytes = c9_big_jar("bigdep", "1");
    let big_cut = 300 * 1024;
    let cdn = RangeServer::new(vec![
        Scripted::ok(main_bytes, "\"m\""),
        Scripted::ok(&big_dep_bytes, "\"b\"").cut(big_cut),
    ]);
    let mut main = curseforge_file(29601, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
    let big_dep = curseforge_dependency_file(
        29602,
        790,
        "big-dep.jar",
        1,
        &cdn,
        &big_dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_project_for(790, "Big Dep"),
        json(serde_json::json!({"data": [big_dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29601));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    assert!(run(&state, &task, request).is_err());
    let row = task_row(&state, &task);
    assert!(
        row.bytes_completed > 0 && row.bytes_completed < big_dep_bytes.len() as u64,
        "expected mid-transfer byte progress on resumable part download, got {}/{}",
        row.bytes_completed,
        row.bytes_total
    );
    assert_eq!(row.bytes_total, (main_bytes.len() + big_dep_bytes.len()) as u64);
    assert_eq!((row.completed, row.total), (1, 2));
    assert!(row.bytes_completed > main_bytes.len() as u64);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_reused_root_with_missing_dependency_counts_only_written_files() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let main_bytes = b"already present root mod jar".as_slice();
    let dep_bytes = b"missing required dependency jar".as_slice();
    fs::write(directory.join("main.jar"), main_bytes).unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(dep_bytes, "\"d\"")]);
    let mut main = curseforge_file(29701, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
    let main_fp = c8_fingerprint_of(main.clone(), main_bytes);
    let dep = curseforge_dependency_file(
        29702,
        789,
        "dependency.jar",
        1,
        &cdn,
        dep_bytes,
        serde_json::json!([]),
    );
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        curseforge_fingerprint_answer(456, main_fp),
        curseforge_project_for(789, "Dependency"),
        json(serde_json::json!({"data": [dep]})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29701));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "main.jar");
    assert!(!installed.already_installed);
    assert_eq!(installed.dependency_count, 1);
    assert_eq!(
        installed.changed_count, 1,
        "the reused unchanged root file must not be counted as added or updated"
    );
    assert_eq!(
        installed.warning.as_deref(),
        Some("已校验 1 个必需前置，本次新增或更新 1 个资源")
    );
    assert_eq!(cdn.count(), 1, "only the missing dependency is downloaded");
    let row = task_row(&state, &task);
    assert_eq!(serde_json::to_value(&row).unwrap()["networkBytes"], dep_bytes.len() as u64);
    let total = (main_bytes.len() + dep_bytes.len()) as u64;
    assert_eq!((row.completed, row.total), (2, 2));
    assert_eq!((row.bytes_completed, row.bytes_total), (total, total));
    assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
    assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_curseforge_unknown_class_dependency_is_check_only_and_refuses_install_first() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let main_bytes = b"main depending on unknown class project".as_slice();
    let cdn = RangeServer::new(Vec::new());
    let mut main = curseforge_file(29801, "main.jar", 2, &cdn, main_bytes);
    main["dependencies"] = serde_json::json!([curseforge_dependency(799, 3)]);
    let unknown_class_project = json(serde_json::json!({"data": {
        "id": 799, "gameId": 432, "name": "Unknown Category Dependency", "slug": "unknown-cat",
        "summary": "Unknown classId", "classId": null, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": true
    }}));
    let api = RangeServer::new(vec![
        curseforge_project(),
        json(serde_json::json!({"data": main})),
        unknown_class_project,
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = curseforge_existing_request("456", Some(29801));
    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = run(&state, &task, request).err().unwrap();
    assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
    assert_eq!(error.params["name"], "Unknown Category Dependency");
    assert!(
        error.params.get("folder").is_none(),
        "unknown class has no known target folder: {:?}",
        error.params
    );
    assert_eq!(
        api.count(),
        3,
        "unknown class_id must refuse check-only without fetching dependency files"
    );
    assert_eq!(cdn.count(), 0);
    assert!(!mods(&state).exists());
    assert!(journals(&state).is_empty());
    drop(state);
    cleanup_fixture(root);
}

// ---- C9: resource parts outside the staged copy ----------------------------

const C9_MIB: usize = 1024 * 1024;

/// A jar of more than 2 MiB declaring `mod_id` (stored, so it stays that
/// large), so its download goes through a resumable part.
fn c9_big_jar(mod_id: &str, version: &str) -> Vec<u8> {
    use std::io::Write;
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", stored).unwrap();
    zip.write_all(format!(r#"{{"id":"{mod_id}","version":"{version}"}}"#).as_bytes()).unwrap();
    zip.start_file("data.bin", stored).unwrap();
    zip.write_all(&(0..2 * C9_MIB + 7).map(|index| (index * 31 % 251) as u8).collect::<Vec<_>>()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn c9_only_a_refusing_answer_ends_a_resource_download_at_once() {
    let failure = |status| match crate::parts::classify(status, None, 0, 10) {
        crate::parts::Reply::Fail(message) => message,
        other => panic!("{status}: {other:?}"),
    };
    for status in [400, 403, 404, 410] {
        assert!(refused(&failure(status)), "{status}");
    }
    for status in [408, 429, 500, 503] {
        assert!(!refused(&failure(status)), "{status}");
    }
    assert!(!refused(crate::parts::STALLED) && !refused(crate::parts::RANGE_MISMATCH));
}

/// Downloads a Modrinth file of more than 1 MiB from `cdn` into a fresh
/// folder with its own parts folder (`parts`), as an install does.
fn c9_download(
    root: &Path,
    label: &str,
    bytes: &[u8],
    cdn: &RangeServer,
    reuse: Option<&crate::part_store::Reuse>,
) -> (Result<PathBuf, String>, PathBuf) {
    let state = LauncherState::test_fixture(root.join(format!("data-{label}")), Persisted::default(), crate::storage::test_client());
    let directory = root.join(format!("next-{label}"));
    let address: std::net::SocketAddr = cdn.address.parse().unwrap();
    let client = reqwest::Client::builder().no_proxy().resolve("cdn.modrinth.com", address).build().unwrap();
    let file = ResourceFile {
        filename: "big.jar".into(),
        url: c9_url(cdn),
        primary: true,
        size: bytes.len() as u64,
        hashes: FileHashes { sha512: format!("{:x}", Sha512::digest(bytes)) },
    };
    let result = c8_runtime().block_on(download_verified_progress(&state, &file, &directory, reuse, ResourceKind::Mod, client, None));
    (result, directory)
}

fn c9_url(cdn: &RangeServer) -> String {
    format!("http://cdn.modrinth.com:{}/data/big.jar", port(cdn))
}

fn c9_bytes() -> Vec<u8> {
    (0..2 * C9_MIB + 7).map(|index| (index * 7 % 251) as u8).collect()
}

#[test]
fn modrinth_proxy_authentication_ends_small_and_resumable_downloads_immediately() {
    let (root, state) = resource_fixture();
    let parts = crate::part_store::Reuse::new(crate::part_store::PartStore::new(root.join("parts")));
    let runtime = c8_runtime();
    let mut outcomes = Vec::new();
    for tunnel in [true, false] {
        for size in [3, crate::part_store::RESUME_MIN] {
            let proxy = RangeServer::repeating(vec![Scripted::status(407)]);
            let builder = reqwest::Client::builder();
            let (client, url) = if tunnel {
                let tunnel = reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap();
                (builder.proxy(tunnel), "https://cdn.modrinth.com/data/test.jar".to_owned())
            } else {
                (builder.no_proxy().resolve("cdn.modrinth.com", proxy.address.parse().unwrap()), c9_url(&proxy))
            };
            let file = ResourceFile {
                filename: "test.jar".into(), primary: true, url, size,
                hashes: FileHashes { sha512: "a".repeat(128) },
            };
            let result = runtime.block_on(download_verified_progress(
                &state, &file, &root.join("next"), Some(&parts), ResourceKind::Mod, client.build().unwrap(), None,
            ));
            outcomes.push((proxy.count(), result.unwrap_err()));
        }
    }
    drop(state);
    cleanup_fixture(root);
    assert_eq!(outcomes, vec![(1, "proxy.authentication".to_owned()); 4]);
}

#[test]
fn modrinth_cooldown_applies_to_one_shot_and_resumable_requests() {
    let (root, state) = resource_fixture();
    let bytes = c9_bytes();
    let cdn = RangeServer::new(vec![
        Scripted::status(503).with_headers(vec![("Retry-After", "60".into())]),
        Scripted::ranged(&bytes, "\"unexpected\""),
    ]);
    let (first, _) = c9_download(&root, "small", &bytes[..20], &cdn, None);
    assert_eq!(first.unwrap_err(), MODRINTH_RATE_LIMITED);
    let parts = crate::part_store::Reuse::new(crate::part_store::PartStore::new(root.join("parts")));
    let (second, _) = c9_download(&root, "large", &bytes, &cdn, Some(&parts));
    assert_eq!(second.unwrap_err(), MODRINTH_RATE_LIMITED);
    assert_eq!(cdn.count(), 1);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_a_large_modrinth_file_retries_only_what_a_retry_can_change() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
    let bytes = c9_bytes();
    let store = |label: &str| crate::part_store::PartStore::new(root.join(format!("parts-{label}")));
    let empty = |label: &str| c9_tree(&root.join(format!("parts-{label}"))).is_empty();

    // A 404 ends at once.
    let cdn = RangeServer::new(vec![Scripted::status(404), Scripted::ranged(&bytes, "\"a\"")]);
    let (result, _) = c9_download(&root, "404", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store("404"))));
    assert_eq!(result.unwrap_err(), "Modrinth 资源下载失败（HTTP 404）");
    assert_eq!(cdn.count(), 1);

    // A 5xx is tried three times.
    let cdn = RangeServer::new(vec![Scripted::status(503), Scripted::status(503), Scripted::status(503), Scripted::ranged(&bytes, "\"b\"")]);
    let (result, _) = c9_download(&root, "503", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store("503"))));
    assert_eq!(result.unwrap_err(), "Modrinth 资源下载失败（HTTP 503）");
    assert_eq!(cdn.count(), 3);

    // Tries that continue the part are free: four cuts, then the rest.
    let cut = 300 * 1024;
    let mut script = vec![Scripted::ok(&bytes, "\"c\"").cut(cut)];
    script.extend((0..3).map(|_| Scripted::ranged(&bytes, "\"c\"").cut(cut)));
    script.push(Scripted::ranged(&bytes, "\"c\""));
    let cdn = RangeServer::new(script);
    let (result, directory) = c9_download(&root, "cuts", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store("cuts"))));
    assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
    assert_eq!(cdn.count(), 5);
    assert_eq!(cdn.header(4, "range").as_deref(), Some(format!("bytes={}-", 4 * cut).as_str()));
    assert_eq!(c9_tree(&directory), ["big.jar"]);
    assert!(empty("cuts"));
    // Had the stage failed, the verified file goes back to its part, complete.
    let reuse = crate::part_store::Reuse::new(store("kept"));
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"k\"")]);
    let (result, directory) = c9_download(&root, "kept", &bytes, &cdn, Some(&reuse));
    assert!(result.is_ok());
    reuse.restore();
    assert!(c9_tree(&directory).is_empty(), "{:?}", c9_tree(&directory));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
    assert!(store("kept").open(&key, bytes.len() as u64).unwrap().unwrap().complete());

    // A declared size that disagrees with the metadata ends at once.
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes[..bytes.len() - 1], "\"d\""), Scripted::ranged(&bytes, "\"d\"")]);
    let (result, _) = c9_download(&root, "size", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store("size"))));
    assert_eq!(result.unwrap_err(), crate::parts::SIZE_MISMATCH);
    assert_eq!(cdn.count(), 1);

    // So does a body longer than the file, and its bytes are not kept.
    let longer = [bytes.as_slice(), b"extra"].concat();
    let cdn = RangeServer::new(vec![Scripted::ok(&longer, "\"e\"").without_length(), Scripted::ranged(&bytes, "\"e\"")]);
    let (result, directory) = c9_download(&root, "overrun", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store("overrun"))));
    assert_eq!(result.unwrap_err(), crate::part_store::OVERRUN);
    assert_eq!(cdn.count(), 1);
    assert!(empty("overrun"), "{:?}", c9_tree(&root.join("parts-overrun")));
    assert!(c9_tree(&directory).is_empty());

    // A connection the library reports in English gets the launcher's wording.
    // Port 1 refuses. A port just given back may already serve another test.
    let mut gone = RangeServer::new(Vec::new());
    gone.address = "127.0.0.1:1".into();
    let (result, _) = c9_download(&root, "gone", &bytes, &gone, Some(&crate::part_store::Reuse::new(store("gone"))));
    let error = result.unwrap_err();
    assert!(!error.is_ascii() && error.starts_with("Modrinth "), "{error}");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c9_the_parts_folder_of_a_game_root_is_found_from_the_live_folder_and_remembered() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
    let game = root.join("game");
    fs::create_dir_all(game.join("versions/fabric-test/mods")).unwrap();
    let state = LauncherState::test_fixture(
        root.join("data"),
        Persisted {
            config: crate::models::Config { game_directory: game.to_string_lossy().into_owned(), ..Default::default() },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let tail = |path: &Path| path.components().rev().take(3).map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>();
    let store = resource_parts(&state, &game.join("versions/fabric-test/mods")).expect("inside the game root");
    assert_eq!(tail(store.root()), ["parts", ".launcher-temp", "game"]);
    // Cleaned at startup even when the game root is set elsewhere later.
    let swept: Vec<_> = crate::part_store::startup_stores(&state.data_dir, None).iter().map(|store| store.root().to_path_buf()).collect();
    assert!(swept.contains(&store.root().to_path_buf()), "{swept:?}");
    // The data directory's own folder is swept anyway and is not recorded.
    let inside = resource_parts(&state, &root.join("data").join("mods")).expect("inside the data directory");
    assert_eq!(inside.root(), root.join("data").join(".launcher-temp").join("parts"));
    assert_eq!(crate::part_store::startup_stores(&state.data_dir, None).len(), 3);
    let record = fs::read_to_string(root.join("data").join(".launcher-temp").join("part-folders.json")).unwrap();
    assert_eq!(serde_json::from_str::<Vec<PathBuf>>(&record).unwrap(), [store.root().to_path_buf()]);
    // Elsewhere: no part, the one-go download.
    assert!(resource_parts(&state, &root.join("elsewhere").join("mods")).is_none());
    drop(state);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c9_a_part_that_cannot_be_had_again_ends_the_download_with_its_tries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
    let bytes = c9_bytes();
    let size = bytes.len() as u64;
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), size).unwrap();
    let store = crate::part_store::PartStore::new(root.join("parts"));
    // Bytes of the right length that fail the hash, as often as asked.
    let wrong: Vec<u8> = bytes.iter().map(|byte| byte ^ 0x5A).collect();
    let cdn = RangeServer::new((0..4).map(|_| Scripted::ok(&wrong, "\"g\"")).collect());
    // Once the first try threw its part away, another download takes it.
    let (taken, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let (taken_tx, taken_rx) = taken;
    let (release_tx, release_rx) = release;
    let other = {
        let (store, key, sent) = (store.clone(), key.clone(), cdn.sent.clone());
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while sent.load(std::sync::atomic::Ordering::SeqCst) < size as usize && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            while std::time::Instant::now() < deadline {
                if let Ok(Some(part)) = store.open(&key, size) {
                    taken_tx.send(()).unwrap();
                    let _ = release_rx.recv_timeout(Duration::from_secs(60));
                    drop(part);
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };
    let (result, directory) = c9_download(&root, "taken", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store.clone())));
    assert!(taken_rx.recv_timeout(Duration::from_secs(1)).is_ok(), "the other download took the part");
    release_tx.send(()).unwrap();
    other.join().unwrap();
    assert_eq!(result.unwrap_err(), "资源 SHA-512 或大小校验失败，未安装该文件");
    assert_eq!(cdn.count(), 1, "no fresh round of tries after the part was taken");
    assert!(c9_tree(&directory).is_empty());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c9_a_resumed_part_that_fails_the_hash_is_thrown_away_and_downloaded_again() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
    let bytes = c9_bytes();
    let store = crate::part_store::PartStore::new(root.join("parts"));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
    let cdn = RangeServer::new(vec![Scripted::ranged(&bytes, "\"w\""), Scripted::ranged(&bytes, "\"w\"")]);
    // A part from this origin whose first MiB is wrong.
    let mut part = store.open(&key, bytes.len() as u64).unwrap().unwrap();
    let origin = crate::sources::origin(&reqwest::Url::parse(&c9_url(&cdn)).unwrap());
    part.restart(crate::part_store::Validator { origin, etag: Some("\"w\"".into()), last_modified: None }).unwrap();
    part.append(&vec![0xAA; C9_MIB]).unwrap();
    part.sync().unwrap();
    drop(part);
    let (result, directory) = c9_download(&root, "wrong", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store.clone())));
    assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
    assert_eq!(cdn.header(0, "range").as_deref(), Some(format!("bytes={C9_MIB}-").as_str()), "the kept bytes were tried");
    assert_eq!(cdn.header(1, "range"), None, "then the whole file");
    assert_eq!(c9_tree(&directory), ["big.jar"]);
    assert!(c9_tree(&root.join("parts")).is_empty());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c9_a_part_that_cannot_be_used_means_the_one_go_download() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
    let bytes = c9_bytes();
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
    // Held by another download: that part is left alone.
    let store = crate::part_store::PartStore::new(root.join("parts"));
    let mut held = store.open(&key, bytes.len() as u64).unwrap().unwrap();
    held.restart(crate::part_store::Validator { origin: "http://other.example".into(), etag: None, last_modified: None }).unwrap();
    held.append(&bytes[..1000]).unwrap();
    held.sync().unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"h\"")]);
    let (result, directory) = c9_download(&root, "held", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store.clone())));
    assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
    assert_eq!(cdn.header(0, "range"), None);
    assert_eq!(c9_tree(&directory), ["big.jar"], "nothing but the file in the folder");
    drop(held);
    let kept = store.open(&key, bytes.len() as u64).unwrap().unwrap();
    assert_eq!(kept.done(), 1000, "the other download's part is left as it was");
    drop(kept);
    // A parts folder that cannot be created.
    fs::write(root.join("blocker"), b"a file where the folder would be").unwrap();
    let blocked = crate::part_store::PartStore::new(root.join("blocker").join("parts"));
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"b\"")]);
    let (result, directory) = c9_download(&root, "blocked", &bytes, &cdn, Some(&crate::part_store::Reuse::new(blocked)));
    assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
    assert_eq!(c9_tree(&directory), ["big.jar"]);
    // Another file already under that name is refused before any download.
    let directory = root.join("next-taken");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("big.jar"), b"user bytes").unwrap();
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"t\"")]);
    let (result, _) = c9_download(&root, "taken", &bytes, &cdn, Some(&crate::part_store::Reuse::new(store)));
    assert!(result.is_err());
    assert_eq!(cdn.count(), 0);
    assert_eq!(fs::read(directory.join("big.jar")).unwrap(), b"user bytes");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn c9_a_curseforge_update_that_fails_after_its_download_keeps_the_verified_file() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = c8_jar("example", "old");
    fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
    // The disabled name the update needs is taken by another file.
    fs::write(directory.join("new.jar.disabled"), b"another file").unwrap();
    let new_bytes = c9_big_jar("example", "new");
    let size = new_bytes.len() as u64;
    let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"s\"")]);
    let current = c8_fingerprint_of(curseforge_file(19000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
    let new_file = curseforge_file(19001, "new.jar", 2, &cdn, &new_bytes);
    let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let before = c8_snapshot(&directory);
    let update = || {
        crate::curseforge_updates::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar.disabled", 19001, None,
        )
    };
    let error = c8_expect_error(c8_runtime().block_on(update()), "an update whose disabled name is taken");
    assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("已存在同名的停用文件")), "{error:?}");
    assert_eq!(c8_snapshot(&directory), before);
    assert!(journals(&state).is_empty());
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &format!("{:x}", sha1::Sha1::digest(&new_bytes)), size).unwrap();
    assert!(
        crate::part_store::PartStore::new(c9_parts(&root)).open(&key, size).unwrap().unwrap().complete(),
        "the verified file went back to its part"
    );
    fs::remove_file(directory.join("new.jar.disabled")).unwrap();
    let installed = c8_runtime().block_on(update()).unwrap();
    assert_eq!(installed.file_name, "new.jar.disabled");
    assert_eq!(fs::read(directory.join("new.jar.disabled")).unwrap(), new_bytes);
    assert_eq!(cdn.count(), 1, "the file was downloaded once");
    assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0]);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_a_cancel_after_the_downloads_hands_them_back_to_their_parts() {
    let (root, state) = resource_fixture();
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("kept.jar"), b"live file").unwrap();
    let bytes = c9_bytes();
    let size = bytes.len() as u64;
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), size).unwrap();
    let reuse = crate::part_store::Reuse::new(crate::part_store::PartStore::new(c9_parts(&root)));
    let task = state.control.begin("resource", "fixture", "Fixture").unwrap();
    let (reused, shared, verified, part_key, cancelled) = (&reuse, &state, &bytes, &key, &task);
    // The downloads are in place, then the install is cancelled at the
    // check before the journal.
    let result = c8_runtime().block_on(resource_transactions::stage_commit_checked(
        &state,
        &directory,
        "Fixture",
        Vec::new(),
        None,
        Some(&reuse),
        |_, _, _| true,
        |next, _| async move {
            let file = next.join("big.jar");
            fs::write(&file, verified).map_err(|e| e.to_string())?;
            reused.add(part_key, size, &file);
            shared.control.cancel(cancelled);
            Ok(())
        },
    ));
    assert_eq!(result.unwrap_err(), CANCELLED);
    state.control.finish(&task, Some(CANCELLED));
    assert_eq!(c9_tree(&directory), ["kept.jar"], "the live folder is unchanged");
    assert!(journals(&state).is_empty());
    let history = directory.parent().unwrap().join(".launcher-resource-history");
    assert!(c9_tree(&history).is_empty(), "{:?}", c9_tree(&history));
    let mut part = crate::part_store::PartStore::new(c9_parts(&root)).open(&key, size).unwrap().unwrap();
    assert!(part.complete(), "the verified file is a complete part");
    let mut kept = Vec::new();
    part.hash_prefix(|chunk| kept.extend_from_slice(chunk)).unwrap();
    assert_eq!(kept, bytes);
    drop(part);
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_a_curseforge_update_downloads_in_one_go_when_the_parts_folder_cannot_be_used() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = c8_jar("example", "old");
    fs::write(directory.join("old.jar"), &old_bytes).unwrap();
    // A file where the parts folder would be.
    fs::write(root.join(".launcher-temp"), b"not a folder").unwrap();
    let new_bytes = c9_big_jar("example", "new");
    let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"f\"")]);
    let current = c8_fingerprint_of(curseforge_file(21000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
    let new_file = curseforge_file(21001, "new.jar", 2, &cdn, &new_bytes);
    let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let installed = c8_runtime()
        .block_on(crate::curseforge_updates::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 21001, None,
        ))
        .unwrap();
    assert_eq!(installed.file_name, "new.jar");
    assert_eq!(fs::read(directory.join("new.jar")).unwrap(), new_bytes);
    assert!(!directory.join("old.jar").exists());
    assert_eq!((cdn.count(), cdn.header(0, "range")), (1, None));
    assert_eq!(fs::read(root.join(".launcher-temp")).unwrap(), b"not a folder");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_a_resumed_curseforge_part_that_fails_the_hash_is_thrown_away() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = c8_jar("example", "old");
    fs::write(directory.join("old.jar"), &old_bytes).unwrap();
    let new_bytes = c9_big_jar("example", "new");
    let size = new_bytes.len() as u64;
    let cdn = RangeServer::new(vec![Scripted::ranged(&new_bytes, "\"x\""), Scripted::ranged(&new_bytes, "\"x\"")]);
    let current = c8_fingerprint_of(curseforge_file(18000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
    let new_file = curseforge_file(18001, "new.jar", 2, &cdn, &new_bytes);
    let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &format!("{:x}", sha1::Sha1::digest(&new_bytes)), size).unwrap();
    let store = crate::part_store::PartStore::new(c9_parts(&root));
    let mut part = store.open(&key, size).unwrap().unwrap();
    let origin = crate::sources::origin(&reqwest::Url::parse(new_file["downloadUrl"].as_str().unwrap()).unwrap());
    part.restart(crate::part_store::Validator { origin, etag: Some("\"x\"".into()), last_modified: None }).unwrap();
    part.append(&vec![0x55; C9_MIB]).unwrap();
    part.sync().unwrap();
    drop(part);
    let before = c8_snapshot(&directory);
    let update = || {
        crate::curseforge_updates::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 18001, None,
        )
    };
    let error = c8_expect_error(c8_runtime().block_on(update()), "a resumed part with wrong bytes");
    assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("SHA-1")), "{error:?}");
    assert_eq!(cdn.header(0, "range").as_deref(), Some(format!("bytes={C9_MIB}-").as_str()));
    assert_eq!(c8_snapshot(&directory), before);
    assert!(journals(&state).is_empty());
    assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0], "the bad part is gone");
    let installed = c8_runtime().block_on(update()).unwrap();
    assert_eq!(cdn.header(1, "range"), None, "the next update downloads the whole file");
    assert_eq!(fs::read(directory.join(&installed.file_name)).unwrap(), new_bytes);
    drop(state);
    cleanup_fixture(root);
}

/// The launcher's parts folder for this fixture's game root.
fn c9_parts(root: &Path) -> PathBuf {
    root.join(".launcher-temp").join("parts")
}

/// How many bytes the part for `key` (`<algo>-<hex>-<size>`) recorded.
fn c9_recorded(root: &Path, key: &str) -> u64 {
    let text = fs::read_to_string(c9_parts(root).join(format!("{key}.json"))).expect("the part keeps its record");
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["done"].as_u64().unwrap()
}

/// Every file under `path`, relative, with `/` separators.
fn c9_tree(path: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                pending.push(entry_path);
            } else if !crate::parts::scanner_copy(&entry.file_name().to_string_lossy()) {
                found.push(entry_path.strip_prefix(path).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

/// Runs `work` and cancels `task` once the CDN has sent `bytes` bytes.
fn c9_cancel_after<T>(state: &LauncherState, task: &str, cdn: &RangeServer, bytes: usize, work: impl std::future::Future<Output = T>) -> T {
    c8_runtime().block_on(async {
        let cancel = async {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while cdn.sent.load(std::sync::atomic::Ordering::SeqCst) < bytes && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // Let the launcher read what was sent before the cancel.
            tokio::time::sleep(Duration::from_millis(300)).await;
            state.control.cancel(task);
        };
        futures_util::future::join(work, cancel).await.0
    })
}

#[test]
fn c9_a_cancelled_modrinth_install_keeps_its_part_outside_the_stage_and_the_next_install_resumes() {
    let (root, state) = resource_fixture();
    let bytes: Vec<u8> = (0..2 * C9_MIB + 7).map(|index| (index * 13 % 251) as u8).collect();
    let key = format!("sha512-{:x}-{}", sha2::Sha512::digest(&bytes), bytes.len());
    // The first answer stops after 1 MiB; the second follows the request's Range.
    let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"r1\"").stall(C9_MIB), Scripted::ranged(&bytes, "\"r1\"")]);
    let version = modrinth_version("resumed", 1, &cdn, &bytes);
    let api = RangeServer::new(vec![
        modrinth_project(),
        json(version.clone()),
        modrinth_project(),
        json(version),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let request = modrinth_request(Some("resumed"));
    let history = mods(&state).parent().unwrap().join(".launcher-resource-history");

    let task = state.control.reserve_resource(request.clone()).unwrap();
    let error = c9_cancel_after(&state, &task, &cdn, C9_MIB, run_resource_request(&state, None, &task, request.clone()))
        .err()
        .expect("the install was cancelled");
    assert_eq!(error.code, "download.cancelled", "{error:?}");
    assert!(!mods(&state).join("resumed.jar").exists());
    assert!(journals(&state).is_empty());
    assert!(c9_tree(&history).is_empty(), "no staged copy is left: {:?}", c9_tree(&history));
    let done = c9_recorded(&root, &key);
    assert!(done > 0 && done <= C9_MIB as u64, "{done}");

    let task = state.control.reserve_resource(request.clone()).unwrap();
    let installed = run(&state, &task, request).unwrap().installed().unwrap();
    assert_eq!(installed.file_name, "resumed.jar");
    assert_eq!(fs::read(mods(&state).join("resumed.jar")).unwrap(), bytes);
    assert_eq!(cdn.header(1, "range").as_deref(), Some(format!("bytes={done}-").as_str()), "the second install resumes");
    assert_eq!(serde_json::to_value(task_row(&state, &task)).unwrap()["networkBytes"], bytes.len() as u64 - done);
    assert_eq!(cdn.header(1, "if-range").as_deref(), Some("\"r1\""), "only if the file is unchanged");
    assert_eq!(
        cdn.sent.load(std::sync::atomic::Ordering::SeqCst),
        C9_MIB + bytes.len() - done as usize,
        "only the missing bytes are sent again"
    );
    let journals = journals(&state);
    assert_eq!(journals.len(), 1);
    assert!(!journals[0].contains(".part") && !journals[0].contains(".json"), "{}", journals[0]);
    assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0], "the published part leaves nothing behind");
    drop(state);
    cleanup_fixture(root);
}

#[test]
fn c9_a_cancelled_curseforge_update_keeps_its_part_and_the_next_update_resumes() {
    let (root, state) = resource_fixture();
    save_curseforge_key(&state);
    let directory = mods(&state);
    fs::create_dir_all(&directory).unwrap();
    let old_bytes = c8_jar("example", "old");
    let copy_bytes = c8_jar("example", "2");
    fs::write(directory.join("old.jar"), &old_bytes).unwrap();
    fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
    let new_bytes = c9_big_jar("example", "new");
    let key = format!("sha1-{:x}-{}", sha1::Sha1::digest(&new_bytes), new_bytes.len());
    let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"c1\"").stall(C9_MIB), Scripted::ranged(&new_bytes, "\"c1\"")]);
    let current = c8_fingerprint_of(curseforge_file(17000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
    let new_file = curseforge_file(17001, "new.jar", 2, &cdn, &new_bytes);
    // The second update is answered from the 5-minute answer cache.
    let api = RangeServer::new(vec![
        c8_fingerprint_answer(current),
        curseforge_project(),
        json(serde_json::json!({"data": new_file})),
    ]);
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let before = c8_snapshot(&directory);
    let update = || {
        crate::curseforge_updates::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 17001, None,
        )
    };

    let task = state.control.begin("resource-update", "old.jar", "更新资源及必需前置").unwrap();
    let error = c8_expect_error(c9_cancel_after(&state, &task, &cdn, C9_MIB, update()), "a cancelled update");
    state.control.finish(&task, Some(CANCELLED));
    assert_eq!(error.code, "download.cancelled", "{error:?}");
    assert_eq!(c8_snapshot(&directory), before, "the folder is unchanged");
    assert!(journals(&state).is_empty());
    let done = c9_recorded(&root, &key);
    assert!(done > 0 && done <= C9_MIB as u64, "{done}");

    let task = state.control.begin("resource-update", "old.jar", "更新资源及必需前置").unwrap();
    let installed = c8_runtime().block_on(update()).unwrap();
    state.control.finish(&task, None);
    assert_eq!(installed.file_name, "new.jar");
    assert_eq!(cdn.header(1, "range").as_deref(), Some(format!("bytes={done}-").as_str()), "the second update resumes");
    assert_eq!(cdn.header(1, "if-range").as_deref(), Some("\"c1\""), "only if the file is unchanged");
    assert_eq!(cdn.sent.load(std::sync::atomic::Ordering::SeqCst), C9_MIB + new_bytes.len() - done as usize);
    // The resumed file still goes through the duplicate rules: the other copy is set aside.
    let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["new.jar"]);
    assert_eq!(fs::read(directory.join("new.jar")).unwrap(), new_bytes);
    assert!(installed.warning.as_deref().is_some_and(|warning| warning.contains("example-2.jar")), "{:?}", installed.warning);
    assert_eq!(journals(&state).len(), 1);
    assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0]);
    let rolled_back = resource_transactions::rollback(&directory, installed.update_id.as_deref().unwrap()).unwrap();
    assert_eq!(rolled_back.status, "rolledBack");
    assert_eq!(c8_snapshot(&directory), before, "rollback restores both old files");
    drop(state);
    cleanup_fixture(root);
}
