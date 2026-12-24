use crate::{lwjgl::*, patched_lwjgl::BUILDS, staging::StagingDirectory};
use serde_json::json;
use std::io::Write;

fn write_jar(path: &Path, entry: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut archive = zip::ZipWriter::new(fs::File::create(path).unwrap());
    archive.start_file(entry, zip::write::SimpleFileOptions::default()).unwrap();
    archive.write_all(b"fixture").unwrap();
    archive.finish().unwrap();
}

struct Fixture {
    root: StagingDirectory,
    libraries: PathBuf,
    java: JavaRuntime,
    instance: Instance,
    metadata: Value,
    classpath: String,
    build: Build,
}

impl Fixture {
    fn new() -> Self {
        let root = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let libraries = root.path().join("libraries");
        fs::create_dir(&libraries).unwrap();
        let exe = root.path().join("java.exe");
        let mut header = [0u8; 256];
        header[..2].copy_from_slice(b"MZ");
        header[60] = 128;
        header[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        fs::write(&exe, header).unwrap();
        fs::write(libraries.join("core.jar"), b"official core").unwrap();
        fs::write(libraries.join("native.jar"), b"official natives").unwrap();
        let metadata = json!({
            "_launcherBaseId":"1.21", "id":"My modpack",
            "libraries":[
                {"name":"org.lwjgl:lwjgl:3.3.3@jar","downloads":{"artifact":{"path":"core.jar"}}},
                {"name":"org.lwjgl:lwjgl:3.3.3:natives-windows","downloads":{"artifact":{"path":"native.jar"}}},
                {"name":"org.lwjgl:lwjgl:3.3.3:natives-windows-arm64","downloads":{"artifact":{"path":"arm.jar"}}},
                {"name":"org.lwjgl:lwjgl:3.3.3:natives-windows-x86","downloads":{"artifact":{"path":"x86.jar"}}},
                {"name":"org.lwjgl:lwjgl:3.3.3:natives-linux","rules":[{"action":"allow","os":{"name":"linux"}}]}
            ]
        });
        write_jar(&libraries.join("arm.jar"), "windows/arm64/org/lwjgl/lwjgl.dll");
        write_jar(&libraries.join("x86.jar"), "windows/x86/org/lwjgl/lwjgl.dll");
        write_jar(&root.path().join("versions/game/game.jar"), "net/minecraft/client/main/Main.class");
        let classpath = crate::game_launch::build_classpath(&metadata, root.path(), "game").unwrap();
        Self {
            root,
            libraries,
            metadata,
            classpath,
            java: JavaRuntime {
                path: exe.to_str().unwrap().into(),
                version: "21".into(),
                major: 21,
                is_64bit: true,
            },
            instance: Instance {
                id: "survival".into(),
                ..Default::default()
            },
            build: Build {
                version: "3.3.3",
                minecraft: &["1.21"],
                core_sha1: "01f61231321892d833d210ca48302596ab4dbfb3",
                natives_sha1: "b8d845d37e1bd0571581d411c09238a6aa2d8380",
                original_sha256: "6937a88ca040eede519ec4dd1da65f662fb44c82e7b72328046c47020fc03bb4",
                original_size: 12,
                entry: "windows/x64/org/lwjgl/lwjgl.dll",
                ..BUILDS[4]
            },
        }
    }

    fn launch(&self) -> Launch<'_> {
        Launch {
            enabled: true,
            windows_x64: true,
            java: &self.java,
            instance: Some(&self.instance),
            global_jvm: "",
            environment_override: false,
            metadata: &self.metadata,
            libraries: &self.libraries,
            classpath: &self.classpath,
            natives: self.root.path(),
        }
    }

    fn jvm(&self) -> Vec<String> {
        vec!["-cp".into(), self.classpath.clone()]
    }

    fn check(&self) -> Result<&str, &'static str> {
        self.launch()
            .select(&self.jvm(), &[self.build])
            .map(|build| build.version)
    }

    fn repack(&self, path: &str, bytes: &[u8]) {
        let mut archive = zip::ZipWriter::new(fs::File::create(self.libraries.join("native.jar")).unwrap());
        archive
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(bytes).unwrap();
        archive.finish().unwrap();
    }
}

#[test]
fn accepts_the_resolved_windows_jars_and_ignores_other_architectures() {
    let f = Fixture::new();
    assert_eq!(f.check(), Ok("3.3.3"));
}

#[test]
fn child_with_a_different_maven_group_cannot_shadow_mojangs_lwjgl() {
    let mut f = Fixture::new();
    let child = json!({"id":"loader", "libraries":[{
        "name":"example.fork:lwjgl:3.3.3", "downloads":{"artifact":{"path":"alternative.jar"}}
    }]});
    f.metadata = crate::merged_profile::merge_metadata(&f.metadata, &child).unwrap();
    let other = f.libraries.join("alternative.jar");
    write_jar(&other, "example/Loader.class");
    f.classpath = crate::game_launch::build_classpath(&f.metadata, f.root.path(), "game").unwrap();
    assert!(f.classpath.split(';').next().unwrap().ends_with("alternative.jar"));
    assert_eq!(f.check(), Ok("3.3.3"));
    for entry in ["org/lwjgl/opengl/GL.class", "org/lwjgl/system/jemalloc/JEmalloc.class"] {
        write_jar(&other, entry);
        assert_eq!(f.check(), Ok("3.3.3"));
    }
    for entry in [
        "org/lwjgl/system/Library.class",
        "org/lwjgl/system/libffi/LibFFI.class",
        "META-INF/versions/17/org/lwjgl/system/Library.class",
        "windows/x64/org/lwjgl/lwjgl.dll",
        "lwjgl.dll",
    ] {
        write_jar(&other, entry);
        assert_eq!(f.check(), Err("competing or unreadable LWJGL classpath entry"), "{entry}");
        let command = tokio::process::Command::new("java");
        for enabled in [true, false] {
            let launch = Launch { enabled, ..f.launch() };
            let choice = launch.prepare(&f.jvm(), &[f.build], &profile(&f), &command, &[]);
            assert!(launch.race_warning(&f.jvm(), &choice).is_none(), "{entry}");
        }
    }
}

#[test]
fn a_manifest_cannot_extend_the_checked_classpath_silently() {
    let f = Fixture::new();
    let client = f.root.path().join("versions/game/game.jar");
    let write_manifest = |body: &[u8]| {
        let mut archive = zip::ZipWriter::new(fs::File::create(&client).unwrap());
        archive.start_file("META-INF/MANIFEST.MF", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(body).unwrap();
        archive.finish().unwrap();
    };
    write_manifest(b"Manifest-Version: 1.0\r\n\r\nName: example\r\nClass-Path: ignored.jar\r\n");
    assert_eq!(f.check(), Ok("3.3.3"));
    write_manifest(b"Manifest-Version: 1.0\r\nClass-Path: fork.jar\r\n\r\n");
    assert!(f.check().is_err());
}

#[test]
fn competing_native_resource_in_the_client_jar_also_keeps_the_original() {
    let f = Fixture::new();
    let client = f.root.path().join("versions/game/game.jar");
    write_jar(&client, f.build.entry);
    assert!(f.check().is_err());
    fs::write(client, b"unreadable jar").unwrap();
    assert!(f.check().is_err());
}

#[test]
fn accepts_a_repacked_native_only_for_the_exact_original_entry_and_bytes() {
    let f = Fixture::new();
    f.repack(f.build.entry, b"official dll");
    assert_eq!(f.check(), Ok("3.3.3"));
    f.repack("somewhere/lwjgl.dll", b"official dll");
    assert_eq!(f.check(), Err("Windows natives do not match Mojang's files"));
    f.repack(f.build.entry, b"changed! dll");
    assert!(f.check().is_err());
    f.repack(f.build.entry, b"official dll!");
    assert!(f.check().is_err());
}

#[test]
fn repacked_natives_cannot_supply_a_second_core() {
    let f = Fixture::new();
    let mut archive = zip::ZipWriter::new(fs::File::create(f.libraries.join("native.jar")).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    archive.start_file(f.build.entry, options).unwrap();
    archive.write_all(b"official dll").unwrap();
    archive.start_file("org/lwjgl/system/Library.class", options).unwrap();
    drop(archive.finish().unwrap());
    assert_eq!(f.check(), Err("competing or unreadable LWJGL classpath entry"));
}

#[test]
fn checks_the_legacy_extraction_classifier_even_when_it_has_no_classpath_artifact() {
    let mut f = Fixture::new();
    f.build.version = "3.2.2";
    f.build.entry = "lwjgl.dll";
    f.build.minecraft = &["1.16.5"];
    f.metadata = json!({
        "_launcherBaseId":"1.16.5",
        "libraries":[
            {"name":"org.lwjgl:lwjgl:3.2.2","downloads":{"artifact":{"path":"core.jar"}}},
            {"name":"org.lwjgl:lwjgl:3.2.2","natives":{"windows":"natives-windows"},
                "downloads":{"classifiers":{"natives-windows":{"path":"native.jar","url":"",
                    "sha1":"b8d845d37e1bd0571581d411c09238a6aa2d8380"}}}}
        ]
    });
    f.classpath = crate::game_launch::build_classpath(&f.metadata, f.root.path(), "game").unwrap();
    f.repack("lwjgl.dll", b"official dll");
    fs::write(f.root.path().join("lwjgl.dll"), b"official dll").unwrap();
    assert_eq!(f.check(), Ok("3.2.2"));
    let mut jvm = f.jvm();
    jvm.push(format!("-Djava.library.path={}", process_path_text(f.root.path()).unwrap()));
    let launch = Launch { enabled: false, ..f.launch() };
    assert!(launch.race_warning(&jvm, &Err("setting disabled".into())).is_some());
    f.repack("lwjgl.dll", b"pack dll");
    assert!(f.check().is_err());
}

#[test]
fn ignores_claimed_core_hash_if_file_changed() {
    let mut f = Fixture::new();
    f.metadata["libraries"][0]["downloads"]["artifact"]["sha1"] = json!(f.build.core_sha1);
    fs::write(f.libraries.join("core.jar"), b"customized").unwrap();
    assert_eq!(f.check(), Err("LWJGL core jar does not match Mojang's file"));
    fs::remove_file(f.libraries.join("core.jar")).unwrap();
    assert!(f.check().is_err());
}

#[test]
fn ignores_claimed_native_hash_if_file_changed_or_missing() {
    let mut f = Fixture::new();
    f.metadata["libraries"][1]["downloads"]["artifact"]["sha1"] = json!(f.build.natives_sha1);
    fs::write(f.libraries.join("native.jar"), b"customized").unwrap();
    assert_eq!(f.check(), Err("Windows natives do not match Mojang's files"));
    fs::remove_file(f.libraries.join("native.jar")).unwrap();
    assert!(f.check().is_err());
}

#[test]
fn rejects_ambiguous_missing_or_mixed_libraries() {
    let mut f = Fixture::new();
    let original = f.metadata.clone();
    for index in [0, 1] {
        f.metadata = original.clone();
        f.metadata["libraries"].as_array_mut().unwrap().remove(index);
        assert_eq!(f.check(), Err("missing or ambiguous LWJGL libraries"));
        f.metadata = original.clone();
        let mut extra = original["libraries"][index].clone();
        extra["downloads"]["artifact"]["path"] = json!("x86.jar");
        f.metadata["libraries"].as_array_mut().unwrap().push(extra);
        assert!(f.check().is_err());
    }
    f.metadata = original;
    f.metadata["libraries"][1]["name"] = json!("org.lwjgl:lwjgl:3.3.2:natives-windows");
    assert!(f.check().is_err());
}

#[test]
fn rejects_unlisted_releases_snapshots_and_unpatched_versions() {
    let mut f = Fixture::new();
    f.metadata["_launcherBaseId"] = json!("24w12a");
    assert_eq!(f.check(), Err("Minecraft release is not covered"));
    f.metadata["_launcherBaseId"] = json!("1.21");
    for version in ["3.1.6", "3.3.4", "3.3.5", "3.4.0"] {
        f.metadata["libraries"][0]["name"] = json!(format!("org.lwjgl:lwjgl:{version}"));
        assert!(f.check().is_err());
    }
}

#[test]
fn setting_off_keeps_the_original() {
    let f = Fixture::new();
    let launch = Launch {
        enabled: false,
        ..f.launch()
    };
    assert_eq!(launch.select(&f.jvm(), &[f.build]).err(), Some("setting disabled"));
}

#[test]
fn starts_without_an_instance_keep_the_original() {
    let f = Fixture::new();
    let launch = Launch {
        instance: None,
        ..f.launch()
    };
    assert_eq!(launch.select(&f.jvm(), &[f.build]).err(), Some("no instance"));
}

#[test]
fn only_windows_x64_is_eligible() {
    let f = Fixture::new();
    let launch = Launch {
        windows_x64: false,
        ..f.launch()
    };
    assert_eq!(launch.select(&f.jvm(), &[f.build]).err(), Some("requires Windows x64"));
}

#[test]
fn java_must_report_64_bit() {
    let mut f = Fixture::new();
    for report in ["Java Client VM", "unknown"] {
        let text = format!("openjdk version \"21\"\n{report}");
        f.java.is_64bit = crate::java_runtimes::parse_java_version_output(&text).unwrap().2;
        assert_eq!(f.check(), Err("Java is not confirmed x64"));
    }
}

#[test]
fn java_machine_must_be_known_and_x64() {
    let f = Fixture::new();
    let mut header = fs::read(&f.java.path).unwrap();
    for machine in [0xaa64u16, 0x14c, 0] {
        header[132..134].copy_from_slice(&machine.to_le_bytes());
        fs::write(&f.java.path, &header).unwrap();
        assert_eq!(f.check(), Err("Java is not confirmed x64"));
    }
    fs::write(&f.java.path, b"unknown").unwrap();
    assert!(f.check().is_err());
    fs::remove_file(&f.java.path).unwrap();
    assert!(f.check().is_err());
}

#[test]
fn h1_bootstrap_classpath_disables_injection() {
    let f = Fixture::new();
    for flag in ["-Xbootclasspath:", "-Xbootclasspath/p:", "-Xbootclasspath/a:"] {
        let arg = format!(r"{flag}C:\mods\fork.jar");
        let mut args = f.jvm();
        args.push(arg.clone());
        assert_eq!(f.launch().select(&args, &[f.build]).err(), Some("existing LWJGL override"));
        assert!(environment_override(|_| Some(arg.clone().into())));
    }
}

#[test]
fn respects_the_global_override_even_when_instance_options_replace_it() {
    let f = Fixture::new();
    for arg in [r#"-Dorg.lwjgl.librarypath="C:\My Mods""#, "-Dorg.lwjgl.libname"] {
        let launch = Launch {
            global_jvm: arg,
            ..f.launch()
        };
        assert_eq!(
            launch.select(&f.jvm(), &[f.build]).err(),
            Some("existing LWJGL override")
        );
    }
}

#[test]
fn respects_instance_and_version_jvm_properties_including_a_previous_insertion() {
    let f = Fixture::new();
    for arg in ["-Dorg.lwjgl.librarypath", "-Dorg.lwjgl.libname=other.dll"] {
        for pos in [0, 2] {
            let mut jvm = f.jvm();
            jvm.insert(pos, arg.into());
            assert_eq!(
                f.launch().select(&jvm, &[f.build]).err(),
                Some("existing LWJGL override")
            );
        }
    }
    let mut jvm = f.jvm();
    jvm.push("-Dorg.lwjgl.libname.other=1".into());
    assert!(f.launch().select(&jvm, &[f.build]).is_ok());
}

#[test]
fn respects_each_java_environment_override() {
    let f = Fixture::new();
    for name in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"] {
        for arg in [
            r#"-Dfoo=bar "-Dorg.lwjgl.libname=C:\a b.dll""#,
            "-Dorg.lwjgl.librarypath",
        ] {
            let override_found = environment_override(|key| (key == name).then(|| arg.into()));
            assert!(override_found, "{name} {arg}");
            let launch = Launch {
                environment_override: override_found,
                ..f.launch()
            };
            assert!(launch.select(&f.jvm(), &[f.build]).is_err());
        }
    }
    assert!(!environment_override(|_| Some("-Dother=true".into())));
}

#[test]
fn vm_options_file_in_global_options_keeps_the_original() {
    let f = Fixture::new();
    let launch = Launch { global_jvm: r#"-XX:VMOptionsFile="C:\My Games\jvm.txt""#, ..f.launch() };
    assert_eq!(launch.select(&f.jvm(), &[f.build]).err(), Some("existing LWJGL override"));
}

#[test]
fn vm_options_file_in_effective_instance_options_keeps_the_original() {
    let f = Fixture::new();
    let custom = custom_jvm_arguments(r"-XX:VMOptionsFile=C:\Games\jvm.txt").unwrap();
    let mut jvm = crate::game_launch::launcher_jvm_options(vec![], vec![], &custom, || Ok("tmp".into())).unwrap();
    jvm.extend(f.jvm());
    assert!(jvm.contains(&custom[0]));
    assert_eq!(f.launch().select(&jvm, &[f.build]).err(), Some("existing LWJGL override"));
}

#[test]
fn vm_options_file_in_java_environment_keeps_the_original() {
    for name in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"] {
        assert!(environment_override(|key| (key == name).then(|| "-XX:VMOptionsFile=options".into())), "{name}");
    }
}

#[test]
fn does_not_patch_a_version_that_replaces_the_resolved_classpath() {
    let f = Fixture::new();
    let mut jvm = f.jvm();
    jvm.extend(["-cp".into(), "other.jar".into()]);
    assert_eq!(f.launch().select(&jvm, &[f.build]).err(), Some("custom Java classpath"));
}

#[test]
fn libname_is_one_absolute_argument_after_jvm_options_and_before_main() {
    for first in ["@launcher.args", "-Xmx1G"] {
        let mut command = tokio::process::Command::new("java");
        command.arg(first);
        let tail = vec!["game.Main".to_string(), "--demo".to_string()];
        let path = library_path(Path::new("C:/Game Data/patched-lwjgl/3.3.3/lwjgl.dll")).unwrap();
        append_game(&mut command, &tail, Some(&path));
        assert_eq!(
            command.as_std().get_args().collect::<Vec<_>>(),
            [
                first,
                r"-Dorg.lwjgl.libname=C:\Game Data\patched-lwjgl\3.3.3\lwjgl.dll",
                "game.Main",
                "--demo"
            ]
        );
    }
}

#[test]
fn an_unusable_path_keeps_the_original_command_line() {
    assert!(library_path(Path::new("relative/lwjgl.dll")).is_err());
    let mut command = tokio::process::Command::new("java");
    command.arg("@jvm");
    append_game(&mut command, &["game.Main".into()], None);
    assert_eq!(command.as_std().get_args().collect::<Vec<_>>(), ["@jvm", "game.Main"]);
}

const DLL: &str = r"C:\Data Folder\patched-lwjgl\3.3.3\lwjgl.dll";

fn applied() -> Applied {
    Applied::new(&BUILDS[4], DLL.to_owned(), "survival", 0)
}

fn profile(f: &Fixture) -> LauncherState {
    let mut profile = crate::models::Persisted::default();
    profile.instances.push(f.instance.clone());
    profile.instances.push(Instance {
        id: "other".into(),
        ..Default::default()
    });
    LauncherState::test_fixture(f.root.path().into(), profile, reqwest::Client::new())
}

#[test]
fn h1_properties_and_argument_dumps_do_not_disable_a_build() {
    let f = Fixture::new();
    let state = profile(&f);
    let attempt = applied();
    attempt.observe(&format!("    org.lwjgl.libname = {DLL}"));
    attempt.observe(&format!("JVM args: -Dorg.lwjgl.libname={DLL}"));
    attempt.observe(&format!("Unloading {DLL}"));
    attempt.observe(&format!("Downloading {DLL}"));
    attempt.observe("ModResolutionException");
    assert!(attempt.failure_notice(&state, false, false, false).is_none());
    assert!(state.snapshot().unwrap().instances[0].failed_patched_lwjgl_sha256.is_none());
}

#[test]
fn failure_notice_names_the_build_and_only_blocks_it_for_the_failing_instance() {
    let mut f = Fixture::new();
    let state = profile(&f);
    let attempt = applied();
    attempt.observe(&format!("java.lang.UnsatisfiedLinkError: {DLL}: Can't load library"));
    let notice = attempt.failure_notice(&state, false, false, true);
    assert_eq!(
        notice,
        Some(json!({
            "code": "patchedLwjglLoadFailed",
            "params": {"instanceId":"survival", "version":"3.3.3", "sha256":BUILDS[4].patched_sha256, "persisted":true}
        }))
    );
    let saved: crate::models::Persisted =
        serde_json::from_slice(&fs::read(f.root.path().join("state.json")).unwrap()).unwrap();
    f.instance = saved.instances[0].clone();
    f.build.patched_sha256 = BUILDS[4].patched_sha256;
    assert_eq!(f.check(), Err("this build failed to load for this instance"));
    f.build.patched_sha256 = BUILDS[3].patched_sha256;
    assert!(f.check().is_ok(), "an updated build may retry");
    f.instance = saved.instances[1].clone();
    f.build.patched_sha256 = BUILDS[4].patched_sha256;
    assert!(f.check().is_ok(), "another instance is independent");
}

#[test]
fn early_failure_requires_the_exact_file_and_excludes_clean_and_requested_exits() {
    let f = Fixture::new();
    let state = profile(&f);
    let attempt = applied();
    attempt.observe("Loading c:/data folder/patched-lwjgl/3.3.3/LWJGL.DLL");
    assert!(attempt.failure_notice(&state, false, false, false).is_some());
    assert!(attempt.failure_notice(&state, true, false, false).is_none());
    assert!(attempt.failure_notice(&state, false, true, false).is_none());
    assert!(attempt.failure_notice(&state, false, false, true).is_none());
    let unrelated = applied();
    unrelated.observe(&format!("java.lang.UnsatisfiedLinkError: {DLL}.other"));
    unrelated.observe(r"java.lang.UnsatisfiedLinkError: D:\game\lwjgl.dll");
    assert!(unrelated.failure_notice(&state, false, false, false).is_none());
}

#[test]
fn a_reset_while_the_game_is_running_is_not_undone_by_its_exit() {
    let f = Fixture::new();
    let state = profile(&f);
    let attempt = Applied::new(&BUILDS[4], DLL.into(), "survival", 1);
    attempt.observe(&format!("Loading {DLL}"));
    let notice = attempt.failure_notice(&state, false, false, false).unwrap();
    assert_eq!(notice["params"]["persisted"], false);
    assert!(!f.root.path().join("state.json").exists());
}

#[test]
fn failure_notice_does_not_promise_fallback_if_the_state_cannot_be_saved() {
    let f = Fixture::new();
    let state = profile(&f);
    fs::create_dir(f.root.path().join("state.json")).unwrap();
    let attempt = applied();
    attempt.observe(&format!("Loading {DLL}"));
    let notice = attempt.failure_notice(&state, false, false, false).unwrap();
    assert_eq!(notice["params"]["persisted"], false);
}

#[test]
fn follow_overrides_disarm_stock_retry_even_when_patching_is_disabled() {
    let f = Fixture::new();
    let state = profile(&f);
    let command = tokio::process::Command::new("java");
    for extra in [
        vec!["-cp", "replacement-3.3.5.jar"],
        vec!["-Dorg.lwjgl.libname=other.dll"],
        vec!["-Dorg.lwjgl.librarypath=C:/custom"],
        vec!["-Djava.library.path=C:/custom"],
    ] {
        let mut jvm = f.jvm();
        jvm.extend(extra.into_iter().map(str::to_owned));
        for enabled in [true, false] {
            let launch = Launch { enabled, ..f.launch() };
            let choice = launch.prepare(&jvm, &[f.build], &state, &command, &[]);
            assert!(choice.is_err());
            assert!(launch.race_warning(&jvm, &choice).is_none(), "{jvm:?}, enabled={enabled}");
        }
    }
}

#[test]
fn patched_launch_never_requests_a_race_restart() {
    let f = Fixture::new();
    assert!(f.launch().race_warning(&f.jvm(), &Ok(applied())).is_none());
    let message = f.launch().race_warning(&f.jvm(), &Err("DLL checksum mismatch".into()));
    assert_eq!(message.as_deref(), Some("Voxelight LWJGL patch skipped: DLL checksum mismatch"));
}

#[test]
fn launch_verifies_the_deployed_file_and_falls_back_if_it_cannot_be_repaired() {
    let f = Fixture::new();
    let data = f.root.path();
    let state = profile(&f);
    let command = tokio::process::Command::new("java");
    let choose = || f.launch().prepare(&f.jvm(), &[f.build], &state, &command, &[]);
    let patch = choose().unwrap();
    let dll = data.join("patched-lwjgl/3.3.3/lwjgl.dll");
    assert_eq!(Path::new(&patch.path), dll);
    assert_eq!(patch.info.sha256, BUILDS[4].patched_sha256);
    assert_eq!(fs::read(&dll).unwrap(), BUILDS[4].bytes);
    fs::remove_file(&dll).unwrap();
    fs::create_dir(&dll).unwrap();
    let result = choose();
    assert!(result.is_err());
    assert!(f.launch().race_warning(&f.jvm(), &result).is_some());
}

#[test]
fn another_classifier_cannot_silently_replace_the_extracted_dll() {
    let f = Fixture::new();
    fs::write(f.root.path().join("lwjgl.dll"), b"custom dll").unwrap();
    assert_eq!(f.check(), Err("unpacked lwjgl.dll does not match Mojang's file"));
}

#[test]
fn a_previous_exit_during_launch_preparation_prevents_reusing_the_failed_build() {
    let f = Fixture::new();
    let state = profile(&f);
    let pending = f.launch();
    let previous = applied();
    previous.observe(&format!("Loading {DLL}"));
    previous.failure_notice(&state, false, false, false).unwrap();
    let command = tokio::process::Command::new("java");
    assert_eq!(
        pending.prepare(&f.jvm(), &[f.build], &state, &command, &[]).err(),
        Some("this build failed to load for this instance".into())
    );
}

#[test]
fn a_direct_command_near_the_windows_limit_keeps_its_remaining_space() {
    let f = Fixture::new();
    let state = profile(&f);
    let mut command = tokio::process::Command::new("java");
    command.arg("-cp").arg("x".repeat(32_700));
    assert_eq!(
        f.launch()
            .prepare(&f.jvm(), &[f.build], &state, &command, &["game.Main".into()])
            .err(),
        Some("library path exceeds Java command line limit".into())
    );
}

#[cfg(windows)]
#[test]
fn follow_cp936_path_that_is_also_utf8_still_disables_failed_patch() {
    let f = Fixture::new();
    let state = profile(&f);
    let path = r"C:\Games\茅\patched-lwjgl\3.3.3\lwjgl.dll";
    // C3 A9 encodes 茅 in CP936 and é in UTF-8.
    let line = format!("java.lang.UnsatisfiedLinkError: {}\n", path.replace('茅', "é"));
    let attempt = Applied::new(&BUILDS[4], path.into(), "survival", 0);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut reader = line.as_bytes();
        let shown = next_game_line(&mut reader, Some(&attempt), 936).await.unwrap().unwrap();
        assert_eq!(shown, line.trim_end());
        assert!(attempt.failure_notice(&state, false, false, true).is_some());
    });
}

#[cfg(windows)]
#[test]
fn windows_1252_game_output_triggers_the_fallback_for_an_accented_path() {
    let f = Fixture::new();
    let state = profile(&f);
    let path = r"C:\Games\José\patched-lwjgl\3.3.3\lwjgl.dll";
    let link_error = b"java.lang.UnsatisfiedLinkError: C:\\Games\\Jos\xe9\\patched-lwjgl\\3.3.3\\lwjgl.dll\r\n";
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for bytes in [link_error.as_slice(), format!("java.lang.UnsatisfiedLinkError: {path}\n").as_bytes()] {
            let attempt = Applied::new(&BUILDS[4], path.into(), "survival", 0);
            let mut reader = tokio::io::BufReader::with_capacity(7, bytes);
            let shown = next_game_line(&mut reader, Some(&attempt), 1252).await.unwrap().unwrap();
            assert_eq!(shown, format!("java.lang.UnsatisfiedLinkError: {path}"));
            let notice = attempt.failure_notice(&state, false, false, true).unwrap();
            assert_eq!(notice["code"], "patchedLwjglLoadFailed");
            assert_eq!(notice["params"]["persisted"], true);
        }
        let wrong = Applied::new(&BUILDS[4], path.replace('é', "è"), "survival", 0);
        let mut reader = link_error.as_slice();
        next_game_line(&mut reader, Some(&wrong), 1252).await.unwrap();
        assert!(wrong.failure_notice(&state, false, false, false).is_none());
    });
    assert_eq!(state.snapshot().unwrap().instances[0].failed_patched_lwjgl_sha256.as_deref(),
        Some(BUILDS[4].patched_sha256));
}
