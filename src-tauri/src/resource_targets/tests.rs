
use super::*;

fn version(id: &str, loaders: &[&str], games: &[&str]) -> VersionLite {
    VersionLite {
        dependencies: Vec::new(),
        id: id.into(),
        game_versions: games.iter().map(|value| (*value).into()).collect(),
        loaders: loaders.iter().map(|value| (*value).into()).collect(),
        version_type: "release".into(),
        date_published: "2026-11-08T00:00:00Z".into(),
    }
}

fn manifest() -> Vec<(String, String)> {
    [
        ("26.1-snapshot-1", "snapshot"),
        ("1.21.10", "release"),
        ("1.21.9", "release"),
        ("1.21.1", "release"),
        ("1.20.1", "release"),
    ]
    .into_iter()
    .map(|(id, kind)| (id.into(), kind.into()))
    .collect()
}

#[test]
fn aurora_queue_uses_only_the_selected_versions_dependencies() {
    let mut current = version("current", &["fabric"], &["1.21.1"]);
    let mut older = version("older", &["fabric"], &["1.20.1"]);
    for (file, kind) in [(&mut current, "required"), (&mut older, "incompatible")] {
        file.dependencies.push(ResourceDependency {
            project_id: "aurora-core".into(),
            kind: kind.into(),
            name: None,
        });
    }
    let targets = [
        candidate("Aurora", Some("1.21.1"), Some("fabric")),
        candidate("Aurora Forge", Some("1.21.1"), Some("forge")),
    ];
    let plan = rows(&targets, &[older, current], ResourceKind::Mod);
    assert_eq!(plan[0].resource_version_id.as_deref(), Some("current"));
    assert_eq!(plan[0].dependencies.len(), 1);
    let wire = serde_json::to_value(&plan[0]).unwrap();
    assert_eq!(wire["dependencies"][0]["projectId"], "aurora-core");
    assert_eq!(wire["dependencies"][0]["kind"], "required");
    assert!(plan[1].dependencies.is_empty());
}

fn candidate(id: &str, game: Option<&str>, loader: Option<&str>) -> TargetCandidate {
    TargetCandidate {
        kind: "instance".into(),
        instance_id: Some(id.into()),
        version_id: format!("{id}-profile"),
        name: id.into(),
        game_version: game.map(str::to_string),
        loader: loader.map(str::to_string),
        last_played: None,
        running: false,
    }
}


#[test]
fn u1264_pinned_creation_matrix_and_validation_use_only_the_exact_file() {
    let old = version("older", &["quilt"], &["1.20.1", "future-snapshot"]);
    let plan = build_pinned_plan("fixture", "Fixture", "mod", ResourceKind::Mod, &[], &old, &manifest());
    let suggestion = plan.suggestion.unwrap();
    assert_eq!((suggestion.loader.as_str(), suggestion.game_version.as_str()), ("quilt", "1.20.1"));
    assert_eq!(suggestion.matrix.len(), 1);
    assert_eq!(suggestion.matrix[0].game_versions, ["1.20.1"]);
    assert!(validate_pinned_creation_pair(&old, ResourceKind::Mod, "quilt", "1.20.1").is_ok());
    assert!(validate_pinned_creation_pair(&old, ResourceKind::Mod, "quilt", "1.21.1").is_err());
    assert!(validate_pinned_creation_pair(&old, ResourceKind::Mod, "fabric", "1.20.1").is_err());

    let pack = version("pack", &["minecraft"], &["1.20.1"]);
    assert!(validate_pinned_creation_pair(&pack, ResourceKind::ResourcePack, "vanilla", "1.20.1").is_ok());
    assert!(validate_pinned_creation_pair(&pack, ResourceKind::ResourcePack, "quilt", "1.20.1").is_err());
    let shader = version("shader", &["optifine"], &["1.20.1"]);
    let unsupported = build_pinned_plan("fixture", "Fixture", "shader", ResourceKind::Shader, &[], &shader, &manifest());
    assert!(unsupported.suggestion.is_none());
    assert_eq!(unsupported.unsupported_reason.as_deref(), Some("noPinnedCreationLoader"));
    assert!(validate_pinned_creation_pair(&shader, ResourceKind::Shader, "fabric", "1.20.1").is_err());
}

#[test]
fn suggest_prefers_fabric_and_latest_manifest_release() {
    let versions = vec![
        version(
            "111",
            &["fabric"],
            &["1.21.9", "1.21.10", "1.20.1", "26.1-snapshot-1"],
        ),
        version("222", &["neoforge"], &["1.21.10"]),
    ];
    let suggestion = suggest(&versions, &manifest(), ResourceKind::Mod, "Fabric API").unwrap();
    assert_eq!(suggestion.loader, "fabric");
    assert_eq!(suggestion.game_version, "1.21.10");
    assert_eq!(suggestion.name, "Fabric API");
    assert_eq!(
        suggestion
            .matrix
            .iter()
            .map(|row| row.loader.as_str())
            .collect::<Vec<_>>(),
        ["fabric", "neoforge"]
    );
    assert_eq!(
        suggestion.matrix[0].game_versions,
        ["1.21.10", "1.21.9", "1.20.1"]
    );
}

#[test]
fn suggest_falls_back_neoforge_then_forge_then_quilt() {
    for (loaders, expected) in [
        (vec!["quilt", "forge", "neoforge"], "neoforge"),
        (vec!["quilt", "forge"], "forge"),
        (vec!["quilt"], "quilt"),
    ] {
        let versions = vec![version("111", &loaders, &["1.21.1"])];
        assert_eq!(
            suggest(&versions, &manifest(), ResourceKind::Mod, "Mod")
                .unwrap()
                .loader,
            expected
        );
    }
}

#[test]
fn plan_reports_datapack_plugin_and_empty_projects() {
    for (versions, reason) in [
        (vec![version("111", &["datapack"], &["1.21.1"])], "datapack"),
        (
            vec![version("222", &["paper", "bukkit"], &["1.21.1"])],
            "noSupportedLoader",
        ),
        (vec![], "noVersions"),
    ] {
        let plan = build_plan(
            "111",
            "Project",
            "mod",
            ResourceKind::Mod,
            &[],
            &versions,
            &manifest(),
        );
        assert!(plan.suggestion.is_none());
        assert_eq!(plan.unsupported_reason.as_deref(), Some(reason));
    }
}

#[test]
fn suggest_resourcepack_uses_vanilla() {
    let versions = vec![version("111", &["minecraft"], &["1.21.9", "1.21.10"])];
    let suggestion =
        suggest(&versions, &manifest(), ResourceKind::ResourcePack, "Pack").unwrap();
    assert_eq!(suggestion.loader, "vanilla");
    assert_eq!(suggestion.game_version, "1.21.10");
    assert_eq!(suggestion.matrix[0].loader, "vanilla");
}

#[test]
fn shader_suggestion_uses_fabric_without_requiring_an_iris_mod_version() {
    let versions = vec![version("111", &["iris", "optifine"], &["1.21.1"])];
    let suggestion = suggest(&versions, &manifest(), ResourceKind::Shader, "Shader").unwrap();
    assert_eq!(suggestion.loader, "fabric");
    assert_eq!(suggestion.game_version, "1.21.1");
    assert_eq!(
        validate_request(&versions, ResourceKind::Shader, "vanilla", "1.21.1")
            .unwrap()
            .id,
        "111"
    );
}

#[test]
fn rows_use_resolved_context_and_include_version_directories() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let inherited = candidate("Inherited Fabric", Some("1.21.1"), Some("fabric"));
    let vanilla = candidate("Vanilla", Some("1.21.1"), None);
    let mut directory = candidate("Fabric Directory", Some("1.21.1"), Some("fabric"));
    directory.kind = "version".into();
    directory.instance_id = None;
    let optifine = candidate("OptiFine", Some("1.21.1"), Some("optifine"));
    let rows = rows(
        &[inherited, vanilla, directory, optifine],
        &versions,
        ResourceKind::Mod,
    );
    let inherited = rows
        .iter()
        .find(|row| row.name == "Inherited Fabric")
        .unwrap();
    assert!(inherited.compatible);
    assert_eq!(inherited.game_version, "1.21.1");
    assert_eq!(inherited.resource_version_id.as_deref(), Some("111"));
    let vanilla = rows.iter().find(|row| row.name == "Vanilla").unwrap();
    assert!(!vanilla.compatible);
    assert_eq!(vanilla.reason.as_deref(), Some("vanilla"));
    let optifine = rows.iter().find(|row| row.name == "OptiFine").unwrap();
    assert!(!optifine.compatible);
    assert_eq!(optifine.reason.as_deref(), Some("vanilla"));
    assert!(rows
        .iter()
        .any(|row| row.kind == "version" && row.instance_id.is_none() && row.compatible));
}

#[test]
fn rows_mark_game_loader_running_and_missing_metadata() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let game = candidate("Game", Some("1.20.1"), Some("fabric"));
    let loader = candidate("Loader", Some("1.21.1"), Some("forge"));
    let missing = candidate("Missing", None, None);
    let mut running = candidate("Running", Some("1.21.1"), Some("fabric"));
    running.running = true;
    let rows = rows(
        &[game, loader, missing, running],
        &versions,
        ResourceKind::Mod,
    );
    for (name, reason) in [
        ("Game", "gameVersionMismatch"),
        ("Loader", "loaderMismatch"),
        ("Missing", "metadataMissing"),
        ("Running", "running"),
    ] {
        let row = rows.iter().find(|row| row.name == name).unwrap();
        assert!(!row.compatible);
        assert_eq!(row.reason.as_deref(), Some(reason));
        assert!(row.resource_version_id.is_none());
    }
}

#[test]
fn rows_order_compatible_targets_before_incompatible_then_recent_first() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let mut recent = candidate("Recent", Some("1.21.1"), Some("fabric"));
    recent.last_played = Some("2026-11-08T12:00:00Z".into());
    let mut old = candidate("Old", Some("1.21.1"), Some("fabric"));
    old.last_played = Some("2026-10-01T12:00:00Z".into());
    let vanilla = candidate("Vanilla", Some("1.21.1"), None);
    assert_eq!(
        rows(&[vanilla, old, recent], &versions, ResourceKind::Mod)
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["Recent", "Old", "Vanilla"]
    );
}

#[test]
fn validate_request_rejects_pairs_outside_matrix() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    for (loader, game) in [
        ("fabric", "1.19.2"),
        ("forge", "1.21.1"),
        ("vanilla", "1.21.1"),
        ("paper", "1.21.1"),
    ] {
        let error = validate_request(&versions, ResourceKind::Mod, loader, game).unwrap_err();
        assert_eq!(error.code, "resource.noCompatibleVersion");
        assert_eq!(error.params["gameVersion"], game);
        assert_eq!(error.params["loader"], loader);
    }
}

#[test]
fn validation_and_rows_prefer_release_mod_versions_before_newer_beta() {
    let mut beta = version("222", &["fabric"], &["1.21.1"]);
    beta.version_type = "beta".into();
    let mut release = version("111", &["fabric"], &["1.21.1"]);
    release.date_published = "2026-10-01T00:00:00Z".into();
    let versions = vec![beta, release];
    assert_eq!(
        validate_request(&versions, ResourceKind::Mod, "fabric", "1.21.1")
            .unwrap()
            .id,
        "111"
    );
    let rows = rows(
        &[candidate("Fabric", Some("1.21.1"), Some("fabric"))],
        &versions,
        ResourceKind::Mod,
    );
    assert_eq!(rows[0].resource_version_id.as_deref(), Some("111"));
}

#[test]
fn suggestion_prefers_games_with_release_mod_files_and_keeps_full_matrix() {
    let mut beta = version("222", &["fabric"], &["1.21.10"]);
    beta.version_type = "beta".into();
    let release = version("111", &["fabric"], &["1.21.9"]);
    let suggestion = suggest(&[beta, release], &manifest(), ResourceKind::Mod, "Mod").unwrap();
    assert_eq!(suggestion.game_version, "1.21.9");
    assert_eq!(suggestion.matrix[0].game_versions, ["1.21.10", "1.21.9"]);
}

#[test]
fn suggestion_only_uses_games_present_in_a_nonempty_mojang_manifest() {
    let versions = vec![version("111", &["fabric"], &["99.99", "26.1-snapshot-1"])];
    assert!(suggest(&versions, &manifest(), ResourceKind::Mod, "Mod").is_none());
}

#[test]
fn plan_explains_no_release_games_without_blocking_a_compatible_snapshot_target() {
    let versions = vec![version("111", &["fabric"], &["26.1-snapshot-1"])];
    let plan = build_plan(
        "111",
        "Snapshot Mod",
        "mod",
        ResourceKind::Mod,
        &[],
        &versions,
        &manifest(),
    );
    assert!(plan.targets.is_empty());
    assert!(plan.suggestion.is_none());
    assert_eq!(
        plan.unsupported_reason.as_deref(),
        Some("noReleaseVersions")
    );

    let compatible = build_plan(
        "111",
        "Snapshot Mod",
        "mod",
        ResourceKind::Mod,
        &[candidate(
            "Existing Snapshot",
            Some("26.1-snapshot-1"),
            Some("fabric"),
        )],
        &versions,
        &manifest(),
    );
    assert!(compatible.targets[0].compatible);
    assert!(compatible.suggestion.is_none());
    assert!(compatible.unsupported_reason.is_none());
}

#[test]
fn validation_chooses_newest_release_and_falls_back_to_beta() {
    let mut older = version("111", &["fabric"], &["1.21.1"]);
    older.date_published = "2026-10-01T00:00:00Z".into();
    let newer = version("222", &["fabric"], &["1.21.1"]);
    assert_eq!(
        validate_request(&[older, newer], ResourceKind::Mod, "fabric", "1.21.1")
            .unwrap()
            .id,
        "222"
    );
    let mut beta = version("111", &["fabric"], &["1.21.1"]);
    beta.version_type = "beta".into();
    assert_eq!(
        validate_request(&[beta], ResourceKind::Mod, "fabric", "1.21.1")
            .unwrap()
            .id,
        "111"
    );
}

#[test]
fn resourcepack_rows_support_vanilla_and_loader_profiles_by_game() {
    let versions = vec![version("111", &["minecraft"], &["1.21.1"])];
    let rows = rows(
        &[
            candidate("Vanilla", Some("1.21.1"), None),
            candidate("Fabric", Some("1.21.1"), Some("fabric")),
        ],
        &versions,
        ResourceKind::ResourcePack,
    );
    assert!(rows.iter().all(|row| row.compatible));
}

#[test]
fn suggestion_names_are_trimmed_and_truncated_by_characters() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let title = format!("  {}  ", "模".repeat(90));
    let suggestion = suggest(&versions, &manifest(), ResourceKind::Mod, &title).unwrap();
    assert_eq!(suggestion.name, "模".repeat(80));
}

#[test]
fn missing_manifest_never_synthesizes_a_suggestion_and_preserves_compatible_rows() {
    let versions = vec![version(
        "111",
        &["fabric"],
        &["1.21.9", "1.21.10", "26.1-snapshot-1", "26.1"],
    )];
    for kind in [
        ResourceKind::Mod,
        ResourceKind::ResourcePack,
        ResourceKind::Shader,
    ] {
        let plan = build_plan(
            "111",
            "Project",
            "mod",
            kind,
            &[candidate("Existing", Some("1.21.10"), Some("fabric"))],
            &versions,
            &[],
        );
        assert!(
            plan.suggestion.is_none(),
            "a default requires Mojang release ordering: {kind:?}"
        );
        assert!(plan.unsupported_reason.is_none());
        assert!(plan.targets[0].compatible);
        assert_eq!(plan.targets[0].resource_version_id.as_deref(), Some("111"));
    }
}

#[test]
fn plan_serializes_the_picker_contract_in_camel_case() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let plan = build_plan(
        "111",
        "Mod",
        "mod",
        ResourceKind::Mod,
        &[candidate("Fabric", Some("1.21.1"), Some("fabric"))],
        &versions,
        &manifest(),
    );
    let value = serde_json::to_value(plan).unwrap();
    assert_eq!(value["projectId"], "111");
    assert_eq!(value["projectType"], "mod");
    assert_eq!(value["manifestUnavailable"], false);
    assert_eq!(value["targets"][0]["instanceId"], "Fabric");
    assert_eq!(value["targets"][0]["resourceVersionId"], "111");
    assert_eq!(value["suggestion"]["gameVersion"], "1.21.1");
    assert_eq!(
        value["suggestion"]["matrix"][0]["gameVersions"][0],
        "1.21.1"
    );
    assert!(value.get("unsupportedReason").is_none());
    assert!(value["targets"][0].get("reason").is_none());
    assert!(value.get("manualOnly").is_none());
    assert!(value.get("manualDownload").is_none());
}

#[test]
fn plan_carries_a_manual_download_flag_with_its_reason_page_and_file() {
    let versions = vec![version("111", &["fabric"], &["1.21.1"])];
    let mut plan = build_pinned_plan(
        "111",
        "Mod",
        "mod",
        ResourceKind::Mod,
        &[candidate("Fabric", Some("1.21.1"), Some("fabric"))],
        &versions[0],
        &manifest(),
    );
    for (reason, text) in [
        (ManualReason::DistributionForbidden, "distributionForbidden"),
        (ManualReason::NoDownloadUrl, "noDownloadUrl"),
        (ManualReason::UntrustedUrl, "untrustedUrl"),
    ] {
        plan.mark_manual_download(Some(ManualDownload {
            reason,
            url: "https://www.curseforge.com/minecraft/mc-mods/fixture/files/111".into(),
            display_name: "Fixture 1.0".into(),
            file_name: "fixture-1.0.jar".into(),
        }));
        let value = serde_json::to_value(&plan).unwrap();
        assert_eq!(value["manualOnly"], true);
        assert_eq!(value["manualDownload"]["reason"], text);
        assert_eq!(
            value["manualDownload"]["url"],
            "https://www.curseforge.com/minecraft/mc-mods/fixture/files/111"
        );
        assert_eq!(value["manualDownload"]["displayName"], "Fixture 1.0");
        assert_eq!(value["manualDownload"]["fileName"], "fixture-1.0.jar");
    }
    plan.mark_manual_download(None);
    let value = serde_json::to_value(&plan).unwrap();
    assert!(value.get("manualOnly").is_none());
    assert!(value.get("manualDownload").is_none());
    assert_eq!(plan.targets[0].resource_version_id.as_deref(), Some("111"));
}
