use super::*;
use std::io::Write;

/// A mods folder with small but real JARs.
struct Pack(PathBuf);

impl Pack {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("vx-crash-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::create_dir_all(dir.join("config")).unwrap();
        Self(dir)
    }
    fn game(&self) -> &Path { &self.0 }
    fn fabric(self, file: &str, id: &str, name: &str, entries: &[&str]) -> Self {
        let meta = serde_json::json!({ "schemaVersion": 1, "id": id, "name": name, "version": "1.0.0" }).to_string();
        self.jar(file, "fabric.mod.json", &meta, entries)
    }
    fn forge(self, file: &str, id: &str, name: &str, entries: &[&str]) -> Self {
        let meta = format!("modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"1.0.0\"\ndisplayName=\"{name}\"\n");
        self.jar(file, "META-INF/mods.toml", &meta, entries)
    }
    fn jar(self, file: &str, meta_name: &str, meta: &str, entries: &[&str]) -> Self {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(self.game().join("mods").join(file)).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(meta_name, options).unwrap();
        zip.write_all(meta.as_bytes()).unwrap();
        for entry in entries { zip.start_file(*entry, options).unwrap(); zip.write_all(b"{}").unwrap(); }
        zip.finish().unwrap();
        self
    }
    fn report(&self, text: &str) -> Option<Finding> { explained(find(&Evidence { report: text, ..Default::default() }, self.game())) }
    fn report_on(&self, loader: &str, text: &str) -> Option<Finding> { explained(find(&Evidence { report: text, loader, ..Default::default() }, self.game())) }
    fn log(&self, text: &str) -> Option<Finding> { explained(find(&Evidence { log: text, ..Default::default() }, self.game())) }
}

impl Drop for Pack {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// Every finding has a text in the launcher, and that text names nothing the finding lacks.
fn explained(found: Option<Finding>) -> Option<Finding> {
    static TEXTS: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| serde_json::from_str(include_str!("../../src/i18n/locales/en-US/library.json")).unwrap());
    if let Some(finding) = &found {
        let texts = TEXTS["diagnosis"][finding.topic()].as_object().unwrap_or_else(|| panic!("no text for {finding:?}"));
        for text in texts.values().filter_map(|text| text.as_str()) {
            for (mark, value) in [("{{subject}}", &finding.subject), ("{{file}}", &finding.file), ("{{detail}}", &finding.detail)] {
                assert!(!text.contains(mark) || value.is_some(), "{text} needs {mark}: {finding:?}");
            }
            assert!(!finding.fill(text).contains("{{"));
        }
        assert!(finding.topic() != "loaderAdvice" || !finding.items.is_empty(), "{finding:?}");
    }
    found
}

fn cause(found: &Option<Finding>) -> Option<Cause> { found.as_ref().map(|found| found.cause) }
fn subject(found: &Option<Finding>) -> &str { found.as_ref().and_then(|found| found.subject.as_deref()).unwrap_or_default() }

const FABRIC_LOG: &str = "[16:51:09] [main/INFO]: Loading Minecraft 1.20.1 with Fabric Loader 0.16.14\n[16:51:09] [main/ERROR]: Incompatible mods found!\nnet.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\n";

#[test]
fn copies_what_the_loader_says_to_do() {
    let pack = Pack::new();
    let found = pack.log(&format!("{FABRIC_LOG}确定了一种可能的解决方法，这样做可能会解决你的问题：\n\t - 安装 sodium，0.5.3 版本。\n更多信息：\n\t - 模组 'Indium' (indium) 1.0.27 需要 sodium 的 0.5.3 版本，但没有安装它！\n\t - 模组 'Iris' (iris) 1.6.10 需要 sodium 的 0.5.3 版本，但没有安装它！\n\tat net.fabricmc.loader.impl.FormattedException.ofLocalized(FormattedException.java:51)\n"));
    assert_eq!(cause(&found), Some(Cause::LoaderAdvice));
    assert_eq!(found.unwrap().items, ["安装 sodium，0.5.3 版本。"]);

    let nested = pack.log(&format!("{FABRIC_LOG}A potential solution has been determined, this may resolve your problem:\n\t - Replace mod 'Lithium' (lithium) 0.12.1 with any version that is compatible with:\n\t\t - minecraft 1.20.1\nMore details:\n\t - Mod 'Lithium' (lithium) 0.12.1 requires version 1.20.4 of 'Minecraft' (minecraft)\n")).unwrap();
    assert_eq!(nested.items, ["Replace mod 'Lithium' (lithium) 0.12.1 with any version that is compatible with: minecraft 1.20.1"]);
}

#[test]
fn recognises_the_fabric_api_and_an_old_loader() {
    let pack = Pack::new();
    let found = pack.log(&format!("{FABRIC_LOG}A potential solution has been determined:\n\t - Install fabric, version 0.88.1 or later.\n\t - Install fabric-api, any version.\n\t - Install fabric-renderer-api-v1, version 3.2.0 or later.\nMore details:\n\t - Mod 'Iris' needs it\n"));
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::FabricApi), "Fabric API"));
    // Kotlin support is another mod, although its ID starts the same way.
    let kotlin = pack.log(&format!("{FABRIC_LOG}A potential solution has been determined:\n\t - Install fabric-language-kotlin, any version.\n"));
    assert_eq!(cause(&kotlin), Some(Cause::LoaderAdvice));

    let old = pack.log(&format!("{FABRIC_LOG}A potential solution has been determined:\n\t - Replace mod 'Fabric Loader' (fabricloader) 0.14.23 with version 0.19.5 or later.\nMore details:\n\t - reasons\n")).unwrap();
    assert_eq!((old.cause, old.subject.as_deref(), old.detail.as_deref()), (Cause::LoaderVersion, Some("Fabric Loader"), Some("0.19.5")));

    let sentence = pack.log("[main/INFO]: start\nException in thread \"main\" net.fabricmc.loader.discovery.ModResolutionException: Could not find required mod: malilib requires {fabric @ [>=0.40]}\n\tat net.fabricmc.loader.FabricLoader.load(FabricLoader.java:180)\n");
    assert_eq!(cause(&sentence), Some(Cause::FabricApi));
}

#[test]
fn names_the_mods_that_want_another_minecraft() {
    let pack = Pack::new();
    let found = pack.log(&format!("{FABRIC_LOG}A potential solution has been determined:\n\t - Replace 'Minecraft' (minecraft) 1.18.1 with any version between 1.19.3- (inclusive) and 1.19.4- (exclusive).\nUnmet dependency listing:\n\t - Mod 'Aurora Tools' (aurora-tools) 2.0 requires version 1.19.3 of 'Minecraft' (minecraft)!\n\t\t - 'Minecraft' (minecraft) 1.18.1 is an environment reference\n\t - Mod 'Fabric Command API (v2)' (fabric-command-api-v2) 2.1 requires version 1.19 of 'Minecraft' (minecraft)!\n"));
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::WrongGameVersion), "Aurora Tools, Fabric API"));
}

#[test]
fn aurora_reads_a_separate_missing_mod_warning_only_as_a_last_resort() {
    let pack = Pack::new().forge("aurora-lib.jar", "auroralib", "Aurora Lib", &["net/aurora/lib/Shapes.class"]);
    let heading = "[12:00:00] [main/ERROR]: Missing or unsupported mandatory dependencies:\n";
    let detail = "Mod ID: 'resourcefullib', Requested by: 'ad_astra', Expected range: '[2.1.23,)', Actual version: '[MISSING]'";
    let log = format!("{heading}[12:00:00] [main/WARN]: {detail}\n");
    let found = pack.log(&log);
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::Dependencies), "resourcefullib"));
    assert_eq!(found.unwrap().items, [detail]);
    let output = log.replace("/WARN]", "/WARNING] [loader/]");
    assert_eq!(subject(&find(&Evidence { output: &output, ..Default::default() }, pack.game())), "resourcefullib");
    let report = "java.lang.IllegalStateException: x\n\tat net.aurora.lib.Shapes.a(Shapes.java:1)\n";
    let stronger = find(&Evidence { report, log: &log, ..Default::default() }, pack.game());
    assert_eq!((cause(&stronger), subject(&stronger)), (Some(Cause::ModFailed), "Aurora Lib"));
    let unrelated = log.replace(heading, "[12:00:00] [main/ERROR]: Minecraft has crashed!\n");
    assert_eq!(cause(&pack.log(&unrelated)), None);
    assert_eq!(cause(&pack.log(&log.replace("[MISSING]", "2.0"))), None);
}

#[test]
fn aurora_finds_the_mandatory_list_after_a_generic_start_failure() {
    let pack = Pack::new();
    let heading = "[12:00:00] [main/ERROR]: Failed to start Minecraft\n[12:00:01] [main/ERROR]: Missing or unsupported mandatory dependencies:\n";
    let warning = "[12:00:01] [main/WARN]: Mod ID: 'resourcefullib', Requested by: 'ad_astra', Expected range: '[2.1.23,)', Actual version: '[MISSING]'\n";
    let found = pack.log(&format!("{heading}{warning}"));
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::Dependencies), "resourcefullib"));
    assert_eq!(cause(&pack.log(&format!("{heading}[12:00:02] [main/INFO]: Closing\n{warning}"))), None);
}

#[test]
fn aurora_keeps_compact_loader_warnings_behind_the_crash_report() {
    let pack = Pack::new().forge("aurora-lib.jar", "auroralib", "Aurora Lib", &["net/aurora/lib/Shapes.class"]);
    let log = "[main/ERROR]: Missing or unsupported mandatory dependencies:\n[main/WARN]: Mod ID: 'resourcefullib', Requested by: 'ad_astra', Expected range: '[2.1.23,)', Actual version: '[MISSING]'\n";
    let report = "java.lang.IllegalStateException: x\n\tat net.aurora.lib.Shapes.a(Shapes.java:1)\n";
    let found = find(&Evidence { report, log, ..Default::default() }, pack.game());
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModFailed), "Aurora Lib"));
    assert_eq!(subject(&pack.log(log)), "resourcefullib");
}

#[test]
fn names_missing_forge_mods() {
    let pack = Pack::new().forge("ad_astra.jar", "ad_astra", "Ad Astra", &[]);
    let found = pack.report("---- Minecraft Crash Report ----\nDescription: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed\n-- MOD ad_astra --\nDetails:\n\tMod File: /E:/game/mods/ad_astra.jar\n\tFailure message: Mod §ead_astra§r requires §6resourcefullib§r §o2.1.23 or above§r\n\t\t§7Currently, §6resourcefullib§r§7 is §o§nnot installed\n\tMod Version: 1.15.20\n");
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::Dependencies), "resourcefullib"));
    assert_eq!(found.unwrap().items, ["Mod ad_astra requires resourcefullib 2.1.23 or above. Currently, resourcefullib is not installed"]);

    let language = pack.report("\tMod File: NO FILE INFO\n\tFailure message: Mod File libIPN-forge-1.20-4.0.2.jar needs language provider kotlinforforge:4.3 or above to load\n\tMod File: NO FILE INFO\n\tFailure message: Mod File InventoryProfilesNext.jar needs language provider kotlinforforge:4.3 or above to load\n");
    assert_eq!((cause(&language), subject(&language)), (Some(Cause::Dependencies), "kotlinforforge"));

    let listed = "[main/ERROR] [net.minecraftforge.fml.loading.ModSorter/LOADING]: Missing or unsupported mandatory dependencies:\n\tMod ID: 'geckolib3', Requested by: 'mowziesmobs', Expected range: '[3.0.0,)', Actual version: '[MISSING]'\n";
    let missing = pack.log(&format!("[12:00:00] {listed}"));
    assert_eq!((cause(&missing), subject(&missing)), (Some(Cause::Dependencies), "geckolib3"));
    let loader = pack.log("[13:12:36] [main/ERROR]: Missing or unsupported mandatory dependencies:\n\tMod ID: 'forge', Requested by: 'jei', Expected range: '[47.3.6,)', Actual version: '47.3.5'\n").unwrap();
    assert_eq!((loader.cause, loader.subject.as_deref(), loader.detail.as_deref()), (Cause::LoaderVersion, Some("Forge"), Some("47.3.6")));
    let game = pack.log(&format!("[12:00:00] {}", listed.replace("geckolib3", "minecraft").replace("mowziesmobs", "ad_astra")));
    assert_eq!((cause(&game), subject(&game)), (Some(Cause::WrongGameVersion), "Ad Astra"));

    let old = pack.report("net.minecraftforge.fml.common.MissingModsException: Mod immersiveengineering (Immersive Engineering) requires [forgelin@[1.8.2,), jei]\n\tat net.minecraftforge.fml.common.Loader.sortModList(Loader.java:266)\n");
    assert_eq!((cause(&old), subject(&old)), (Some(Cause::Dependencies), "forgelin, jei"));
}

#[test]
fn names_the_jar_that_is_incomplete() {
    let pack = Pack::new().fabric("whole.jar", "whole", "Whole", &[]);
    let half = pack.game().join("mods/entityculling-fabric-1.6.2.jar");
    std::fs::write(&half, b"PK\x03\x04 only the beginning").unwrap();
    let analyzed = "[16:52:47] [main/ERROR]: Incompatible mods found!\nnet.fabricmc.loader.impl.FormattedException: net.fabricmc.loader.impl.discovery.ModResolutionException: Mod discovery failed!\n\tat net.fabricmc.loader.impl.FormattedException.ofLocalized(FormattedException.java:63)\nCaused by: java.lang.RuntimeException: Error analyzing [E:\\game\\Aurora 湖畔\\mods\\entityculling-fabric-1.6.2.jar]: java.util.zip.ZipException: zip END header not found\n";
    let logged = pack.log(analyzed);
    assert_eq!((cause(&logged), subject(&logged)), (Some(Cause::BrokenJar), "entityculling-fabric-1.6.2.jar"));
    // A library, or a file the player has already removed. "Delete this mod" would lead nowhere.
    std::fs::remove_file(half).unwrap();
    assert_eq!(cause(&pack.log(analyzed)), None);

    // Forge can stop without a word. The files themselves still tell.
    let quiet = "[main/INFO]: ModLauncher running\n[main/INFO]: ModLauncher starting\n";
    assert_eq!(cause(&pack.log(quiet)), None);
    std::fs::write(pack.game().join("mods/half.jar"), b"PK\x03\x04 only the beginning").unwrap();
    let silent = pack.log(quiet);
    assert_eq!((cause(&silent), subject(&silent)), (Some(Cause::BrokenJar), "half.jar"));
    // With another error in the log the file may have been there all along.
    assert_eq!(cause(&pack.log(&format!("{quiet}[main/ERROR]: something else\n"))), None);
}

#[test]
fn blames_the_mod_whose_code_threw() {
    let pack = Pack::new()
        .fabric("chesttidy-2.0.4.jar", "chesttidy", "Chest Tidy", &["io/chesttidy/client/SlotPlan.class"])
        .fabric("wrapper.jar", "wrapper", "Wrapper", &["org/wrapper/Wrap.class"]);
    let trace = "Description: Unexpected error\n\njava.lang.IndexOutOfBoundsException: Index 3 out of bounds for length 3\n\tat java.base/java.util.ArrayList.get(ArrayList.java:427)\n\tat knot//io.chesttidy.client.SlotPlan.rebuild(SlotPlan.java:15)\n\tat knot//net.fabricmc.fabric.api.client.event.lifecycle.v1.ClientTickEvents.lambda$static$2(ClientTickEvents.java:43)\n\tat knot//net.minecraft.class_310.handler$bbb000$fabric-lifecycle-events-v1$onEndTick(class_310.java:10022)\n\tat knot//net.minecraft.class_310.method_1574(class_310.java:1957)\n";
    let found = pack.report(trace).unwrap();
    assert_eq!((found.cause, found.subject.as_deref(), found.file.as_deref()), (Cause::ModFailed, Some("Chest Tidy"), Some("chesttidy-2.0.4.jar")));

    // Deep in the stack a mod merely ran. One call away it is worth a look.
    let near = "Description: Ticking entity\n\njava.lang.NullPointerException: x\n\tat knot//net.minecraft.class_1.a(class_1.java:1)\n\tat knot//org.wrapper.Wrap.run(Wrap.java:1)\n";
    assert_eq!(cause(&pack.report(near)), Some(Cause::ModSuspected));
    let far = near.replace("\tat knot//org", "\tat knot//net.minecraft.class_2.a(class_2.java:1)\n\tat knot//net.minecraft.class_3.a(class_3.java:1)\n\tat knot//net.minecraft.class_4.a(class_4.java:1)\n\tat knot//org");
    assert_eq!(cause(&pack.report(&far)), None);
}

#[test]
fn looks_past_libraries_and_into_mixin_handlers() {
    let pack = Pack::new()
        .fabric("architectury.jar", "architectury", "Architectury", &["dev/architectury/event/EventFactory.class"])
        .fabric("aurora-tools.jar", "aurora-tools", "Aurora Tools", &["net/aurora/Tools.class"]);
    let library = "Description: Tick\n\njava.lang.NullPointerException\n\tat knot//dev.architectury.event.EventFactory.invoke(EventFactory.java:9)\n\tat knot//net.aurora.Tools.tick(Tools.java:4)\n";
    assert_eq!(subject(&pack.report(library)), "Aurora Tools");
    let handler = "Description: Tick\n\njava.lang.NullPointerException\n\tat knot//net.minecraft.class_310.handler$zfa000$aurora-tools$onTick(class_310.java:9000)\n\tat knot//net.minecraft.class_310.method_1574(class_310.java:1957)\n";
    assert_eq!((cause(&pack.report(handler)), subject(&pack.report(handler))), (Some(Cause::ModFailed), "Aurora Tools"));
    // A mod inside another JAR has no file of its own here. Its ID still says enough.
    let nested = pack.report(&handler.replace("aurora-tools", "adventure-platform-fabric")).unwrap();
    assert_eq!((nested.subject.as_deref(), nested.file), (Some("adventure-platform-fabric"), None));
}

#[test]
fn reads_the_name_old_forge_gives() {
    let pack = Pack::new();
    let found = pack.report("Description: There was a severe problem during mod loading that has caused the game to fail\n\nnet.minecraftforge.fml.common.LoaderExceptionModCrash: Caught exception from BuildCraft Lib (buildcraftlib)\nCaused by: java.lang.NoSuchFieldError: logger\n");
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModFailed), "buildcraftlib"));
}

#[test]
fn reads_forge_frames_by_module_and_jar() {
    let pack = Pack::new().forge("[机械动力] create-1.20.1.jar", "create", "Create", &["com/simibubi/create/Create.class"]);
    let module = "Description: Ticking\n\njava.lang.IllegalStateException: x\n\tat TRANSFORMER/create@0.5.1.f/com.simibubi.create.Create.tick(Create.java:3)\n";
    assert_eq!(subject(&pack.report(module)), "Create");
    let jar = "Description: Ticking\n\njava.lang.IllegalStateException: x\n\tat com.simibubi.other.Thing.tick(Thing.java:3) ~[%5b机械动力%5d%20create-1.20.1.jar%23180!/:0.5.1.f] {re:mixin}\n";
    assert_eq!(subject(&pack.report(jar)), "Create");
}

#[test]
fn mixins_name_the_mod_or_own_the_config() {
    let pack = Pack::new().fabric("lithium.jar", "lithium", "Lithium", &["lithium.mixins.json"]);
    let named = pack.log("[16:52:42] [main/ERROR]: Minecraft has crashed!\nCaused by: org.spongepowered.asm.mixin.injection.throwables.InjectionError: Critical injection failure: Callback method x in lithium.mixins.json:world.LevelMixin from mod lithium failed injection check, (0/1) succeeded.\n");
    assert_eq!((cause(&named), subject(&named)), (Some(Cause::MixinFailed), "Lithium"));
    let config = pack.log("[12:00:00] [main/FATAL] [mixin/]: Mixin apply failed lithium.mixins.json:world.LevelMixin -> net.minecraft.world.level.Level\n[12:00:00] [main/ERROR]: Minecraft has crashed!\norg.spongepowered.asm.mixin.transformer.throwables.MixinApplyError: Mixin [lithium.mixins.json:world.LevelMixin] from phase [DEFAULT] in config [lithium.mixins.json] FAILED during APPLY\n");
    assert_eq!((cause(&config), subject(&config)), (Some(Cause::MixinFailed), "Lithium"));
    // The log can end there. A failed optional mixin is only a warning.
    let last = "[12:00:00] [main/FATAL]: Mixin apply failed lithium.mixins.json:world.LevelMixin -> net.minecraft.world.level.Level: InvalidMixinException\n[12:00:01] [main/INFO]: x\n";
    assert_eq!(cause(&pack.log(last)), Some(Cause::MixinFailed));
    assert_eq!(cause(&pack.log(&last.replace("FATAL", "WARN"))), None);
    let later = format!("{last}[12:00:02] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.NullPointerException: x\n\tat net.minecraft.class_310.method_1574(class_310.java:1)\n");
    assert_eq!((cause(&pack.log(&later)), subject(&pack.log(&later))), (Some(Cause::MixinFailed), "Lithium"));
}

/// A mod packed inside another one is not in the folder. Its mixin file still carries its name.
#[test]
fn a_mixin_file_names_a_mod_that_has_no_jar_here() {
    // A mod can bring hundreds of other files, and Create's mixing recipes only look like mixins.
    let others: Vec<String> = (0..300).flat_map(|i| [format!("resourcepacks/dark/{i}.json"), format!("data/outer/recipes/mixing/{i}.json"), format!("{i}.json")]).collect();
    let outer: Vec<&str> = others.iter().map(String::as_str).chain(["outer.mixins.json", "mixins/tool.client.json"]).collect();
    let pack = Pack::new().fabric("outer.jar", "outer", "Outer", &outer).fabric("tool.jar", "tool", "Tool", &[]);
    let log = |config: &str, level: &str| pack.log(&format!("[17:55:02] [pool-3-thread-1/{level}]: Mixin apply failed {config}:MixinItemEntity -> net.minecraft.world.entity.item.ItemEntity: org.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException @Shadow method getItem in {config}:MixinItemEntity was not located in the target class net.minecraft.world.entity.item.ItemEntity. No refMap loaded.\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: @Shadow method getItem in {config}:MixinItemEntity was not located in the target class net.minecraft.world.entity.item.ItemEntity. No refMap loaded.\n\tat org.spongepowered.asm.mixin.transformer.MixinPreProcessorStandard.attachSpecialMethod(MixinPreProcessorStandard.java:442)\n"));
    for (config, name) in [("silentgear.mixins.json", "silentgear"), ("mixins.function_api.json", "function_api"), ("aurora-tools.mixin.json", "aurora-tools"),
        ("aurora.forge.mixins.json", "aurora"), ("valkyrienskies-common.mixins.json", "valkyrienskies"), ("outer.mixins.json", "Outer"), ("mixins/tool.client.json", "Outer")] {
        let found = log(config, "FATAL");
        assert_eq!((cause(&found), subject(&found)), (Some(Cause::MixinFailed), name), "{config}");
    }
    // A module of Fabric API is Fabric API to a player.
    assert_eq!(subject(&log("fabric-networking-api-v1.mixins.json", "FATAL")), "fabric-api");
    // Names that say nothing or could mean two things, and a mixin the loader could do without.
    for (config, level) in [("mixins.json", "FATAL"), ("common.mixins.json", "FATAL"), ("mixins.client.json", "FATAL"), ("mixinextras.init.mixins.json", "FATAL"), ("neoforge.mixins.json", "FATAL"), ("com.aurora.mixins.json", "FATAL"), ("silentgear.mixins.json", "WARN")] {
        assert_eq!(cause(&log(config, level)), None, "{config} {level}");
    }
}

/// The versions of two parts do not belong together: one calls what the other does not have.
#[test]
fn names_both_sides_of_a_version_mismatch() {
    let pack = Pack::new()
        .forge("create-1.20.1-0.5.1.c.jar", "create", "Create", &["com/simibubi/create/content/kinetics/deployer/DeployerFakePlayer.class"])
        .forge("aurora-lib.jar", "auroralib", "Aurora Lib", &["net/aurora/lib/Shapes.class"])
        .forge("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class", "org/lamps/Bulb.class"]);
    let sides_on = |pack: &Pack, loader: &str, text: &str| pack.report_on(loader, text).map(|found| (found.cause, found.subject.unwrap_or_default(), found.detail.unwrap_or_default()));
    let sides = |text: &str| sides_on(&pack, "forge", text);
    let both = |a: &str, b: &str| Some((Cause::VersionMismatch, a.to_owned(), b.to_owned()));
    let create = "---- Minecraft Crash Report ----\nDescription: Ticking block entity\n\njava.lang.NoSuchMethodError: 'void net.minecraftforge.event.entity.EntityEvent$Size.setNewEyeHeight(float)'\n\tat com.simibubi.create.content.kinetics.deployer.DeployerFakePlayer.deployerHasEyesOnHisFeet(DeployerFakePlayer.java:117) ~[create-1.20.1-0.5.1.c.jar%23200!/:0.5.1.c] {re:classloading}\n\tat net.minecraftforge.eventbus.EventBus.post(EventBus.java:315) ~[eventbus-6.0.5.jar%2387!/:?] {}\n";
    assert_eq!(sides(create), both("Create", "Forge"));
    assert_eq!(pack.report_on("forge", create).unwrap().file.as_deref(), Some("create-1.20.1-0.5.1.c.jar"));
    let lamp = |error: &str| format!("Description: Ticking\n\njava.lang.RuntimeException: x\n\tat net.minecraft.world.level.Level.m_1_(Level.java:1)\nCaused by: java.lang.{error}\n\tat org.lamps.Lamp.tick(Lamp.java:4)\n\tat net.minecraft.world.level.Level.m_2_(Level.java:2)\n");
    // Java 8 writes the signature in its own short form.
    assert_eq!(sides(&lamp("NoSuchMethodError: net.aurora.lib.Shapes.round(Lnet/minecraft/util/math/BlockPos;)V")), both("Lamps", "Aurora Lib"));
    assert_eq!(sides(&lamp("NoSuchFieldError: Class net.aurora.lib.Shapes does not have member field 'int ROUND'")), both("Lamps", "Aurora Lib"));
    // Without Fabric API in the folder it is not a matter of versions.
    let hud = lamp("NoClassDefFoundError: net/fabricmc/fabric/api/client/rendering/v1/HudRenderCallback");
    assert_eq!(cause(&pack.report_on("fabric", &hud)), Some(Cause::FabricApi));
    // The class was found, so the API is here in some form.
    let called = lamp("NoSuchMethodError: 'void net.fabricmc.fabric.api.client.rendering.v1.HudRenderCallback.on()'");
    assert_eq!(cause(&pack.report_on("fabric", &called)), Some(Cause::ModFailed));
    // It is in the API's own JAR and did not load all the same.
    let whole = Pack::new().fabric("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class"]).fabric("api.jar", "fabric-api", "Fabric API", &["net/fabricmc/fabric/api/client/rendering/v1/HudRenderCallback.class"]);
    assert_eq!(cause(&whole.report_on("fabric", &hud)), Some(Cause::ModFailed));
    // Quilt has its own, which Fabric cannot use.
    let quilted = Pack::new().fabric("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class"]).fabric("api.jar", "quilted_fabric_api", "Quilted Fabric API", &[]);
    assert_eq!(cause(&quilted.report_on("fabric", &hud)), Some(Cause::FabricApi));
    for (loader, id, name) in [("fabric", "fabric-api", "Fabric API"), ("quilt", "quilted_fabric_api", "Quilted Fabric API")] {
        let pack = Pack::new().fabric("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class"]).fabric("api.jar", id, name, &[]);
        assert_eq!(sides_on(&pack, loader, &hud), both("Lamps", name));
    }
    let hooks = lamp("NoSuchMethodError: 'void net.neoforged.neoforge.event.EventHooks.fire()'");
    assert_eq!(sides_on(&pack, "neoforge", &hooks), both("Lamps", "NeoForge"));
    // A mod that calls a loader which is not here has no version of it to match.
    let alone = Some((Cause::ModFailed, "Lamps".to_owned(), String::new()));
    assert_eq!(sides(&hooks), alone);
    assert_eq!(sides_on(&pack, "neoforge", &lamp("NoClassDefFoundError: net/fabricmc/loader/api/FabricLoader")), alone);
    assert_eq!(sides_on(&pack, "neoforge", &hud), alone);
    assert_eq!(sides_on(&pack, "", &hooks), alone);
    // The class is there, but something else kept it from loading.
    assert_eq!(sides(&lamp("NoClassDefFoundError: net/aurora/lib/Shapes")), alone);
    assert_eq!(sides(&format!("{}Caused by: java.lang.RuntimeException: Attempted to load class cgb for invalid side SERVER\n", lamp("NoClassDefFoundError: net/minecraftforge/client/model/ModelLoader"))), alone);
    for side in ["net/minecraftforge/client/Model for invalid dist DEDICATED_SERVER", "net.minecraftforge.client.Model in environment type SERVER"] {
        assert_eq!(sides(&format!("{}Caused by: java.lang.RuntimeException: Attempted to load class {side}\n", lamp("NoClassDefFoundError: net/minecraftforge/client/Model"))), alone, "{side}");
    }
    let broken = format!("{}Caused by: java.lang.ClassNotFoundException: net.aurora.lib.ShapeHooks\nCaused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [badcompat.mixins.json:ShapesMixin from mod badcompat] FAILED during APPLY\n", lamp("NoClassDefFoundError: net/aurora/lib/ShapeHooks"));
    assert_eq!(sides(&broken), Some((Cause::MixinFailed, "badcompat".to_owned(), String::new())));
    // The class is gone, but only one mod here has its package.
    assert_eq!(sides(&lamp("NoClassDefFoundError: net/aurora/lib/ShapeHooks")), both("Lamps", "Aurora Lib"));
    // Whoever implements an interface that has grown is behind, not the mod that calls it.
    let grown = |interface: &str| format!("Description: Initializing game\n\njava.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by 'auroralib'!\n\tat net.fabricmc.loader.entrypoint.minecraft.hooks.EntrypointUtils.invoke0(EntrypointUtils.java:53)\nCaused by: java.lang.AbstractMethodError: Receiver class org.lamps.Lamp$$Lambda/0x000001cf11112d20 does not define or inherit an implementation of the resolved method 'abstract java.lang.String getModId()' of interface {interface}.\n\tat net.aurora.lib.Shapes.onInitializeClient(Shapes.java:101)\n");
    assert_eq!(sides(&grown("net.aurora.lib.Shapes")), both("Lamps", "Aurora Lib"));
    assert_eq!(sides_on(&pack, "neoforge", &grown("net.neoforged.neoforge.client.gui.IConfigScreenFactory")), both("Lamps", "NeoForge"));
    // Built for another version of the game. The mod that calls it did nothing wrong.
    assert_eq!(sides(&grown("net.minecraft.world.Tickable")), alone);
    // An inner class that is gone, in a class that is still there.
    assert_eq!(sides(&lamp("NoClassDefFoundError: net/aurora/lib/Shapes$Removed")), both("Lamps", "Aurora Lib"));
    // Not two versions: its own class, a class nobody here has, and the game, which another mod may have changed.
    for error in ["NoSuchMethodError: 'void org.lamps.Bulb.off()'", "NoClassDefFoundError: com/unknown/Thing", "NoSuchFieldError: logger",
        "NoSuchMethodError: 'void net.minecraft.world.level.Level.m_9_()'", "NoClassDefFoundError: Could not initialize class net.minecraftforge.common.ForgeHooks"] {
        assert_eq!(sides(&lamp(error)), Some((Cause::ModFailed, "Lamps".to_owned(), String::new())), "{error}");
    }
    // The game's own code made the call. Whose mixin put it there is not known.
    let game = "Description: Ticking\n\njava.lang.NoSuchMethodError: 'void net.aurora.lib.Shapes.round()'\n\tat net.minecraft.world.level.Level.m_1_(Level.java:1)\n\tat org.lamps.Lamp.tick(Lamp.java:4)\n";
    assert_eq!(cause(&pack.report(game)), Some(Cause::ModSuspected));
}

/// Two mods can carry the same helper, and only one of them this part of it.
#[test]
fn an_inner_class_names_its_own_jar() {
    let pack = Pack::new()
        .fabric("aurora.jar", "aurora", "Aurora", &["com/example/Helper.class", "com/example/Helper$Adapter.class"])
        .fabric("lamps.jar", "lamps", "Lamps", &["com/example/Helper.class"]);
    let found = pack.report("Description: Ticking\n\njava.lang.IllegalStateException: x\n\tat com.example.Helper$Adapter.run(Helper.java:12)\n");
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModFailed), "Aurora"));
}

/// The record that ended the game counts. What fails while it closes, or only earns a warning, does not.
#[test]
fn a_later_record_does_not_take_the_blame() {
    let pack = Pack::new()
        .forge("aurora-lib.jar", "auroralib", "Aurora Lib", &["net/aurora/lib/Shapes.class"])
        .forge("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class", "lamps.mixins.json"]);
    let after = |later: &str| {
        let found = pack.log(&format!("[12:00:00] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.IllegalStateException: x\n\tat net.aurora.lib.Shapes.a(Shapes.java:1)\n{later}"));
        assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModFailed), "Aurora Lib"), "{later}");
    };
    after("[12:00:01] [main/WARN]: Mixin apply failed lamps.mixins.json:OptionalMixin\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: @Shadow method x in lamps.mixins.json:OptionalMixin was not located\n");
    after("[12:00:01] [Render thread/ERROR]: x\njava.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by 'lamps'!\n");
    after("[12:00:01] [Render thread/ERROR]: x\njava.lang.RuntimeException: x\nCaused by: java.lang.IllegalStateException: y\n\tat org.lamps.Lamp.tick(Lamp.java:4)\n");
    after("[12:00:01] [main/WARNING]: Optional integration failed\n\tFailure message: Lamps (lamps) has failed to load correctly\n");
    after("[12:00:01] [main/WARN]: Optional integration unavailable\n\tFailure message: Mod lamps requires geckolib 4 or above\n");
    // A whole report that only suspects a mod still says more than what fails after it.
    let suspect = |mods: &str| pack.log(&format!("[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.lang.IllegalStateException: x\nA detailed walkthrough of the error, its code path and all known details is as follows:\n{mods}\n[12:00:01] [main/ERROR]: Shutdown failed\n\tat org.lamps.Lamp.close(Lamp.java:4)\n"));
    let found = suspect("Suspected Mod: Aurora Lib (auroralib)");
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModSuspected), "Aurora Lib"));
    assert_eq!(cause(&suspect("Suspected Mods: NONE")), None);
    // Java writes its own failure without a time in front, so it does not belong to the warning above it.
    let own = pack.log("[12:00:00] [main/ERROR]: Minecraft has crashed!\n[12:00:01] [main/WARN]: Optional integration unavailable\nException in thread \"main\" java.lang.IllegalStateException: x\n\tat org.lamps.Lamp.init(Lamp.java:4)\n");
    assert_eq!((cause(&own), subject(&own)), (Some(Cause::ModFailed), "Lamps"));
    // The fatal record can say nothing at all.
    let warned = pack.log("[12:00:00] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.IllegalStateException: x\n[12:00:01] [main/WARN]: Mixin apply failed lamps.mixins.json:OptionalMixin\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: @Shadow method x in lamps.mixins.json:OptionalMixin was not located\n");
    assert_eq!(cause(&warned), None);
}

/// The server hung, and this is what it was doing when someone looked. That is a lead, not a cause.
#[test]
fn a_watchdog_only_saw_who_was_running() {
    let pack = Pack::new().forge("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class"]);
    let found = pack.report("---- Minecraft Crash Report ----\nDescription: Watching Server\n\njava.lang.Error: ServerHangWatchdog detected that a single server tick took 60.00 seconds (should be max 0.05)\n\tat org.lamps.Lamp.fill(Lamp.java:56)\n\tat net.minecraft.world.World.func_72939_s(World.java:1939)\n");
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModSuspected), "Lamps"));
}

/// Forge says that a mod failed to load, and then why.
#[test]
fn a_version_mismatch_says_more_than_a_mod_that_failed_to_load() {
    let pack = Pack::new().forge("lamps.jar", "lamps", "Lamps", &["org/lamps/Lamp.class"]);
    let report = |inner: &str| format!("---- Minecraft Crash Report ----\nDescription: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed\n\tat net.minecraftforge.fml.CrashReportExtender.dumpModLoadingCrashReport(CrashReportExtender.java:85) ~[forge:?] {{re:classloading}}\n\n\nA detailed walkthrough of the error, its code path and all known details is as follows:\n---------------------------------------------------------------------------------------\n\n-- MOD lamps --\nDetails:\n\tMod File: lamps.jar\n\tFailure message: Lamps (lamps) has failed to load correctly\n\t\tjava.lang.NoSuchMethodError: 'void net.minecraftforge.common.ForgeHooks.x()'\n\tMod Version: 1.0\n\tException message: {inner}\nStacktrace:\n\tat org.lamps.Lamp.<init>(Lamp.java:4) ~[lamps:1.0] {{re:classloading}}\n\tat java.lang.Class.newInstance(Class.java:442) ~[?:1.8.0_281] {{}}\n");
    let found = pack.report_on("forge", &report("java.lang.NoSuchMethodError: 'void net.minecraftforge.common.ForgeHooks.x()'"));
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::VersionMismatch), "Lamps"));
    // The frames belong to another exception, so who made the call is not known.
    assert_eq!(cause(&pack.report(&report("java.lang.IllegalStateException: x"))), Some(Cause::ModFailed));
}

#[test]
fn follows_a_class_that_failed_earlier() {
    let pack = Pack::new().fabric("ferritecore.jar", "ferritecore", "FerriteCore", &["malte0811/ferritecore/Config.class"]);
    let path = pack.game().join("config").join("ferritecore.mixin.properties");
    let found = pack.log(&format!("[16:55:40] [main/INFO]: start\n[16:55:41] [main/ERROR]: x\njava.lang.ExceptionInInitializerError\nCaused by: java.nio.file.AccessDeniedException: {}\n[16:55:42] [main/ERROR]: Minecraft has crashed!\njava.lang.NoClassDefFoundError: Could not initialize class malte0811.ferritecore.Config\n\tat malte0811.ferritecore.Config.a(Config.java:1)\n", path.display()));
    assert_eq!((cause(&found), subject(&found)), (Some(Cause::NoAccess), "config/ferritecore.mixin.properties"));
}

#[test]
fn a_damaged_settings_file_is_not_a_broken_mod() {
    let pack = Pack::new().fabric("ambientrain.jar", "ambientrain", "Ambient Rain", &["com/ambientrain/AmbientRain.class"]);
    let trace = "Description: Initializing game\n\njava.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by 'ambientrain' at 'com.ambientrain.AmbientRain'!\nCaused by: com.google.gson.JsonSyntaxException: Unterminated string at line 5 column 19\n";
    assert_eq!(cause(&pack.report(trace)), Some(Cause::ModFailed));
    std::fs::write(pack.game().join("config/ambientrain.json"), "{\"volume\": 1}").unwrap();
    assert_eq!(cause(&pack.report(trace)), Some(Cause::ModFailed));
    std::fs::write(pack.game().join("config/ambientrain.json"), "{\"volume\": \"0.").unwrap();
    let found = pack.report(trace).unwrap();
    assert_eq!((found.cause, found.file.as_deref(), found.detail.as_deref()), (Cause::BrokenConfig, Some("config/ambientrain.json"), Some("Ambient Rain")));

    let forge = pack.report("net.minecraftforge.fml.config.ConfigFileTypeHandler$ConfigLoadingException: Failed loading config file sophisticatedbackpacks-common.toml of type COMMON for modid sophisticatedbackpacks\nCaused by: com.electronwill.nightconfig.core.io.ParsingException: Not enough data available\n").unwrap();
    assert_eq!((forge.cause, forge.file.as_deref()), (Cause::BrokenConfig, Some("config/sophisticatedbackpacks-common.toml")));
}

#[test]
fn tells_the_kinds_of_memory_apart() {
    let pack = Pack::new().fabric("texturecache.jar", "texturecache", "Smart Texture Cache", &["net/smarttex/SmartTextureCache.class"]);
    let run = |text: &str, args: &str| explained(find(&Evidence { log: text, jvm_arguments: args, ..Default::default() }, pack.game())).unwrap();
    let metaspace = run("[16:50:23] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.OutOfMemoryError: Metaspace\n", "-XX:+UseG1GC -XX:MaxMetaspaceSize=96m");
    assert_eq!((metaspace.cause, metaspace.subject.as_deref()), (Cause::JavaOption, Some("-XX:MaxMetaspaceSize=96m")));
    // A folder can be called anything.
    let folder = run("[16:50:23] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.OutOfMemoryError: Metaspace\n", "-XX:HeapDumpPath=D:\\MaxMetaspaceSize\\x.hprof");
    assert_eq!(folder.cause, Cause::SystemMemory);
    // Nobody set a limit, so the system had no more to give.
    for area in ["Metaspace", "Compressed class space"] {
        let found = run(&format!("[16:50:23] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.OutOfMemoryError: {area}\n"), "-XX:+UseG1GC");
        assert_eq!((found.cause, found.subject), (Cause::SystemMemory, None), "{area}");
    }
    // More memory does not help code that asks for an impossible array.
    let array = "[16:53:21] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.OutOfMemoryError: Requested array size exceeds VM limit\n";
    assert_eq!(find(&Evidence { log: array, ..Default::default() }, pack.game()), None);
    let asked = run(&format!("{array}\tat net.smarttex.SmartTextureCache.grow(SmartTextureCache.java:17)\n"), "");
    assert_eq!((asked.cause, asked.subject.as_deref()), (Cause::ModFailed, Some("Smart Texture Cache")));
    let heap = run("[16:53:21] [Render thread/ERROR]: Out of memory\njava.lang.OutOfMemoryError: Java heap space\n\tat net.minecraft.class_310.method_1574(class_310.java:1957)\n", "");
    assert_eq!((heap.cause, heap.subject), (Cause::HeapMemory, None));
    let leak = run("[16:53:21] [Render thread/ERROR]: Out of memory\njava.lang.OutOfMemoryError: Java heap space\n\tat net.smarttex.SmartTextureCache.lambda$onInitializeClient$0(SmartTextureCache.java:17) ~[texturecache.jar:?]\n\tat net.smarttex.SmartTextureCache$$Lambda$4269/0x0000015f01bce000.onEndTick(Unknown Source) ~[?:?]\n", "");
    assert_eq!((leak.cause, leak.subject.as_deref()), (Cause::HeapMemory, Some("Smart Texture Cache")));
}

#[test]
fn reads_what_java_printed_before_any_log() {
    let pack = Pack::new();
    let run = |output: &str, args: &str| explained(find(&Evidence { output, jvm_arguments: args, ..Default::default() }, pack.game())).unwrap();
    let refused = run("Error occurred during initialization of VM\nOption -XX:+UseShenandoahGC not supported\n", "-XX:+UseShenandoahGC");
    assert_eq!((refused.cause, refused.subject.as_deref()), (Cause::JavaOption, Some("-XX:+UseShenandoahGC")));
    let unknown = run("Unrecognized VM option 'UseZGCC'\nError: Could not create the Java Virtual Machine.\n", "-Xmn256m -XX:+UseZGCC");
    assert_eq!(unknown.subject.as_deref(), Some("-XX:+UseZGCC"));
    let direct = run("[16:54:40] [INFO] [FabricLoader/GameProvider]: Loading Minecraft 1.20.1\n[16:54:40] [ERROR] [FabricLoader/]: Uncaught exception in thread \"main\"\njava.lang.OutOfMemoryError: Cannot reserve 1791045 bytes of direct buffer memory (allocated: 0, limit: 1048576)\n\tat java.base/java.nio.Bits.reserveMemory(Bits.java:178)\n", "-XX:MaxDirectMemorySize=1m");
    assert_eq!((direct.cause, direct.subject.as_deref()), (Cause::JavaOption, Some("-XX:MaxDirectMemorySize=1m")));
    assert_eq!(run("Error occurred during initialization of VM\nCould not reserve enough space for 8388608KB object heap\n", "").cause, Cause::SystemMemory);
    let java = run("Error: LinkageError occurred while loading main class cpw.mods.bootstraplauncher.BootstrapLauncher\n\tjava.lang.UnsupportedClassVersionError: cpw/mods/bootstraplauncher/BootstrapLauncher has been compiled by a more recent version of the Java Runtime (class file version 61.0), this version of the Java Runtime only recognizes class file versions up to 52.0\n", "");
    assert_eq!((java.cause, java.detail.as_deref()), (Cause::JavaTooOld, Some("17")));
}

#[test]
fn a_library_the_player_pointed_to_is_an_option() {
    let pack = Pack::new();
    let text = "[12:00:00] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.UnsatisfiedLinkError: Failed to locate library: lwjgl_custom.dll [in thread \"Render thread\"]\n";
    assert_eq!((cause(&pack.log(text)), subject(&pack.log(text))), (Some(Cause::NativeLibrary), "lwjgl_custom.dll"));
    let own = find(&Evidence { log: text, jvm_arguments: "-Dorg.lwjgl.libname=lwjgl_custom.dll", ..Default::default() }, pack.game()).unwrap();
    assert_eq!((own.cause, own.subject.as_deref()), (Cause::JavaOption, Some("-Dorg.lwjgl.libname=lwjgl_custom.dll")));
}

#[test]
fn reads_a_crash_of_java_itself() {
    let pack = Pack::new().fabric("fastmathplus.jar", "fastmathplus", "FastMath Plus", &["me/fastmath/Tables.class"]);
    let run = |native: &str| explained(find(&Evidence { native, log: "[a] [Render thread/INFO]: fine\n", ..Default::default() }, pack.game())).unwrap();
    let native = "#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ffeba99ed85\n# Problematic frame:\n# V  [jvm.dll+0x7aed85]\n\nJava frames: (J=compiled Java code, j=interpreted, Vv=VM code)\nj  jdk.internal.misc.Unsafe.putDouble(JD)V+4 java.base@17.0.12\nj  me.fastmath.Tables.write()V+29\nj  net.minecraft.class_310.method_1574()V+817\n";
    assert_eq!((run(native).cause, run(native).subject.as_deref()), (Cause::ModFailed, Some("FastMath Plus")));
    let driver = "# Problematic frame:\n# C  [nvoglv64.dll+0xd4a1b2]\n";
    assert_eq!((run(driver).cause, run(driver).subject.as_deref()), (Cause::GraphicsDriver, Some("nvoglv64.dll")));
    let system = run("# Problematic frame:\n# C  [ntdll.dll+0x1a2]\n");
    assert_eq!((system.cause, system.subject, system.detail), (Cause::NativeCrash, None, None));
    let printed = find(&Evidence { output: "[1:00] [w/INFO]: Loading models...\n# A fatal error has been detected by the Java Runtime Environment:\n#\n# Problematic frame:\n# C  [djl_torch.dll+0x10b630]  c10::detail\n", ..Default::default() }, pack.game()).unwrap();
    assert_eq!((printed.cause, printed.subject.as_deref()), (Cause::NativeCrash, Some("djl_torch.dll")));
}

#[test]
fn aurora_prefers_the_fatal_operation_to_a_later_io_warning() {
    let pack = Pack::new().forge("aurora-lib.jar", "auroralib", "Aurora Lib", &["net/aurora/lib/Shapes.class"]);
    let crash = "[12:00:00] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.IllegalStateException: x\n\tat net.aurora.lib.Shapes.a(Shapes.java:1)\n";
    let denied = "[12:00:01] [Render thread/WARN]: Failed to save options\njava.nio.file.AccessDeniedException: D:\\Aurora\\options.txt\n";
    let full = "[12:00:01] [IO-Worker-3/WARNING]: Failed to store chunk [12, -7]\njava.io.IOException: No space left on device\n";
    let config = "[12:00:01] [main/WARN]: Closing\nnet.minecraftforge.fml.config.ConfigFileTypeHandler$ConfigLoadingException: Failed loading config file sophisticatedbackpacks-common.toml of type COMMON for modid sophisticatedbackpacks\nCaused by: java.nio.file.AccessDeniedException: D:\\Aurora\\config\\sophisticatedbackpacks-common.toml\n";
    for warning in [denied, full, config] {
        let found = pack.log(&format!("{crash}{warning}"));
        assert_eq!((cause(&found), subject(&found)), (Some(Cause::ModFailed), "Aurora Lib"));
    }
    // The server could not open its world. A different write failed later.
    let locked = "[12:00:00] [main/ERROR]: Failed to start the minecraft server\njava.nio.file.AccessDeniedException: ./world/session.lock\n";
    assert_eq!(cause(&pack.log(&format!("{locked}{full}"))), Some(Cause::NoAccess));
    // Keep a warning as a lead if no source explains the crash.
    let unknown = "[12:00:00] [main/ERROR]: Minecraft has crashed!\n";
    assert_eq!(cause(&pack.log(&format!("{unknown}{full}"))), Some(Cause::DiskFull));
    assert_eq!(cause(&pack.log(&format!("{unknown}{denied}"))), Some(Cause::NoAccess));
    assert_eq!(cause(&pack.log(&format!("{unknown}{config}"))), Some(Cause::NoAccess));
    // A genuine write failure in the fatal chain still explains a mod frame.
    let write = "Caused by: java.io.UncheckedIOException: java.io.IOException: No space left on device\n";
    assert_eq!(cause(&pack.log(&format!("{crash}{write}{denied}"))), Some(Cause::DiskFull));
}

#[test]
fn names_a_denied_path_and_a_full_disk() {
    let pack = Pack::new();
    let path = pack.game().join("config").join("ferritecore.mixin.properties");
    let denied = pack.log(&format!("[16:55:41] [main/ERROR]: Minecraft has crashed!\nCaused by: java.nio.file.AccessDeniedException: {}\n\tat sun.nio.fs.WindowsException.translateToIOException(WindowsException.java:89)\n", path.display()));
    assert_eq!((cause(&denied), subject(&denied)), (Some(Cause::NoAccess), "config/ferritecore.mixin.properties"));
    let full = pack.log("[16:57:38] [Server thread/ERROR]: Encountered an unexpected exception\nCaused by: java.io.UncheckedIOException: java.io.IOException: 磁盘空间不足。\n");
    assert_eq!(cause(&full), Some(Cause::DiskFull));
}

#[test]
fn a_log_without_a_failure_is_not_given_one() {
    let pack = Pack::new().fabric("debugify.jar", "debugify", "Debugify", &["dev/isxander/debugify/Cache.class"]);
    let harmless = "[16:49:01] [Worker-1/INFO]: [STDERR]: com.google.gson.JsonSyntaxException: x\n[16:49:01] [Worker-1/INFO]: [STDERR]: \tat knot//dev.isxander.debugify.Cache.run(Cache.java:59)\n[16:49:01] [Worker-1/ERROR]: Giving up trying to cache bug descriptions.\n";
    let calm: String = (0..12).map(|i| format!("[16:49:{:02}] [Render thread/INFO]: Created: 256x256x4 atlas {i}\n", i + 5)).collect();
    assert_eq!(cause(&pack.log(&format!("{harmless}{calm}"))), Some(Cause::NoError));
    // Ended right after a class was missing: not a crash report, but not quiet either.
    assert_eq!(cause(&pack.log(&format!("{calm}[16:56:36] [Render thread/WARN] [mixin/]: Error loading class: a/B (java.lang.ClassNotFoundException: a.B)\n"))), None);
    assert_eq!(cause(&pack.log("")), None);
}

#[test]
fn a_log_in_any_language_is_cut_between_characters() {
    // The report's own list of versions follows the failure, so the failure is not the end of the log.
    let pack = Pack::new();
    assert_eq!(cause(&pack.log("[00:00:00] [main/ERROR]: 界 Minecraft has crashed!\nCould not initialize class X\n-- System Details --\n1234\n")), None);
}

#[test]
fn a_name_from_a_log_is_never_used_as_a_path() {
    let pack = Pack::new();
    std::fs::write(pack.game().join("outside.json"), "{\"broken\": ").unwrap();
    for id in ["../outside", &pack.game().join("outside").display().to_string()] {
        let found = pack.report(&format!("java.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by '{id}'!\nCaused by: com.google.gson.JsonSyntaxException: malformed input\n"));
        assert_eq!(cause(&found), Some(Cause::ModFailed), "{id}");
    }
}

#[cfg(windows)]
#[test]
fn a_linked_folder_is_not_searched() {
    let (pack, other) = (Pack::new(), Pack::new());
    std::fs::write(other.game().join("mods/half.jar"), b"PK\x03\x04 only the beginning").unwrap();
    std::fs::write(other.game().join("config/ambientrain.json"), "{\"volume\": ").unwrap();
    for folder in ["mods", "config"] {
        std::fs::remove_dir(pack.game().join(folder)).unwrap();
        let made = std::process::Command::new("cmd").args(["/D", "/C", "mklink", "/J"]).arg(pack.game().join(folder)).arg(other.game().join(folder))
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(made.success());
    }
    let quiet = pack.log("[main/INFO]: ModLauncher running\n[main/INFO]: ModLauncher starting\n");
    let damaged = pack.report("Could not execute entrypoint stage 'client' due to errors, provided by 'ambientrain'!\nCaused by: com.google.gson.JsonSyntaxException: x\n");
    // Take the links away first, so that cleaning up cannot reach through them.
    for folder in ["mods", "config"] { std::fs::remove_dir(pack.game().join(folder)).unwrap(); }
    assert_eq!((cause(&quiet), cause(&damaged)), (None, Some(Cause::ModFailed)));
}

#[test]
fn a_hostile_log_is_read_once() {
    let pack = Pack::new();
    let start = std::time::Instant::now();
    for text in ["Failure message: ".repeat(16_000), "Failure message: a\n".repeat(14_000), "FormattedException: \n".repeat(12_000), "ModResolutionException: \n".repeat(10_000),
        "Caused by: x\n\tat a.b.C.d(E.java:1)\n".repeat(8_000), (0..6_000).map(|i| format!("Mod ID: 'm{i}', Requested by: 'x', Expected range: ''\n")).collect()]
    {
        let _ = pack.report(&format!("Incompatible mods found!\n{text}"));
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(20), "{:?}", start.elapsed());
}

#[test]
fn a_whole_file_is_not_called_damaged() {
    let pack = Pack::new().fabric("healthy.jar", "healthy", "Healthy", &["a/B.class"]);
    let text = "[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.lang.RuntimeException: Error analyzing [E:\\game\\mods\\healthy.jar]: java.lang.IllegalArgumentException\nCaused by: java.util.zip.ZipException: invalid entry CRC\n";
    assert_ne!(cause(&pack.log(text)), Some(Cause::BrokenJar));
    // One byte of the content changed: the list of files is whole, a file is not.
    let path = pack.game().join("mods/healthy.jar");
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.windows(9).position(|part| part == b"a/B.class").unwrap() + 9;
    bytes[at] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    assert_eq!((cause(&pack.log(text)), subject(&pack.log(text))), (Some(Cause::BrokenJar), "healthy.jar"));
    // Windows does not tell the two names apart. A mod that others use can be open without sharing.
    std::fs::rename(&path, pack.game().join("mods/Healthy.jar")).unwrap();
    assert_eq!(cause(&pack.log(text)), Some(Cause::BrokenJar));
    let whole = Pack::new().fabric("Healthy.jar", "healthy", "Healthy", &["a/B.class"]);
    assert_ne!(cause(&whole.log(text)), Some(Cause::BrokenJar));
    // The archive error of another record says nothing about this file.
    let apart = "[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.lang.RuntimeException: Error analyzing [E:\\game\\mods\\gone.jar]: java.lang.IllegalArgumentException\n[12:00:01] [main/ERROR]: java.util.zip.ZipException: x\n";
    assert_ne!(cause(&pack.log(apart)), Some(Cause::BrokenJar));
}

#[test]
fn forge_reads_a_damaged_jar_without_naming_it() {
    let log = "[main/INFO]: ModLauncher running: args []\n[main/INFO]: ModLauncher 10.0.9 starting: java version 17.0.12\n";
    let output = format!("{log}Exception in thread \"main\" cpw.mods.niofs.union.UnionFileSystem$UncheckedIOException: java.util.zip.ZipException: zip END header not found\n\tat cpw.mods.niofs.union.UnionFileSystem.openFileSystem(UnionFileSystem.java:101)\nCaused by: java.util.zip.ZipException: zip END header not found\n");
    let pack = Pack::new().forge("example.jar", "example", "Example", &[]);
    let run = || explained(find(&Evidence { log, output: &output, ..Default::default() }, pack.game()));
    assert_eq!(cause(&run()), None);
    std::fs::write(pack.game().join("mods/half.jar"), b"PK\x03\x04 only the beginning").unwrap();
    assert_eq!((cause(&run()), subject(&run())), (Some(Cause::BrokenJar), "half.jar"));
}

#[test]
fn a_shared_package_does_not_make_an_owner() {
    let pack = Pack::new().fabric("innocent.jar", "innocent", "Innocent", &["com/example/Helper.class"]);
    let trace = |class: &str| format!("Description: Tick\n\njava.lang.IllegalStateException\n\tat knot//com.example.{class}.run({class}.java:12)\n");
    assert_eq!(cause(&pack.report(&trace("Other"))), None);
    assert_eq!(subject(&pack.report(&trace("Helper"))), "Innocent");
}

#[test]
fn a_jar_with_two_mods_names_the_one_that_failed() {
    let meta = "modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\nlicense=\"MIT\"\n[[mods]]\nmodId=\"alpha\"\nversion=\"1\"\ndisplayName=\"Alpha\"\n[[mods]]\nmodId=\"beta\"\nversion=\"1\"\ndisplayName=\"Beta\"\n";
    let pack = Pack::new().jar("both.jar", "META-INF/mods.toml", meta, &["x/A.class"]);
    let trace = |id: &str| format!("Description: Tick\n\njava.lang.IllegalStateException\n\tat TRANSFORMER/{id}@1.0/x.A.run(A.java:12)\n");
    assert_eq!((subject(&pack.report(&trace("alpha"))), subject(&pack.report(&trace("beta")))), ("Alpha", "beta"));
    assert_eq!(pack.report(&trace("beta")).unwrap().file.as_deref(), Some("both.jar"));
}

#[test]
fn the_loaders_advice_is_not_turned_around() {
    let pack = Pack::new();
    let advice = |line: &str| pack.log(&format!("{FABRIC_LOG}A potential solution has been determined:\n\t - {line}\nMore details:\n\t - reasons\n"));
    // The Fabric API is what the other mod has to fit, not what is missing.
    assert_eq!(cause(&advice("Replace mod 'Indium' (indium) 1.0.30 with any version that is compatible with:\n\t\t - fabric-api 0.92.0")), Some(Cause::LoaderAdvice));
    assert_eq!(cause(&advice("Remove mod 'Fabric API' (fabric-api) 0.80.0 (E:\\game\\mods\\fabric-api-0.80.0.jar).")), Some(Cause::LoaderAdvice));
    // An older loader, or a range, is not "this version or newer".
    assert_eq!(cause(&advice("Replace mod 'Fabric Loader' (fabricloader) 0.16.14 with version 0.15.0 or earlier.")), Some(Cause::LoaderAdvice));
    assert_eq!(cause(&advice("Replace mod 'Fabric Loader' (fabricloader) 0.14.9 with any version between 0.14.21 (inclusive) and 0.15.0 (exclusive).")), Some(Cause::LoaderAdvice));
    // Fabric API is here and too new, so "missing or too old" would send the player the wrong way.
    assert_eq!(cause(&advice("Replace mod 'Fabric API' (fabric-api) 0.100.0 with version 0.92.0.")), Some(Cause::LoaderAdvice));
    assert_eq!(cause(&advice("Replace mod 'Fabric API' (fabric-api) 0.80.0 with version 0.92.0 or later.")), Some(Cause::FabricApi));
    let forge = |range: &str| pack.log(&format!("[main/ERROR]: Missing or unsupported mandatory dependencies:\n\tMod ID: 'forge', Requested by: 'example', Expected range: '{range}', Actual version: '47.4.0'\n"));
    assert_eq!((cause(&forge("[47.5,)")), cause(&forge("(,47.3.6)")), cause(&forge("[47.0,47.3]"))), (Some(Cause::LoaderVersion), Some(Cause::LoaderAdvice), Some(Cause::LoaderAdvice)));
    // An upper limit, or "newer than", is not "this version or newer" either.
    for range in ["[47.5,48)", "(47.5,)", "[47.5]", "[47.5,47.6),[47.7,)"] { assert_eq!(cause(&forge(range)), Some(Cause::LoaderAdvice), "{range}"); }
    let wanted = |text: &str| cause(&pack.report(&format!("\tFailure message: Mod example requires forge {text}\n\t\tCurrently, forge is 47.4.0\n")));
    assert_eq!(wanted("47.5 or above"), Some(Cause::LoaderVersion));
    for text in ["above 47.5", "47.5 or above, and below 48", "between 47.5 (inclusive) and 48 (exclusive)", "47.5"] { assert_eq!(wanted(text), Some(Cause::LoaderAdvice), "{text}"); }
    let old = pack.log("[main/INFO]: start\nException in thread \"main\" net.fabricmc.loader.discovery.ModResolutionException: Mod aurora conflicts with fabric @ 0.40\n");
    assert_eq!(cause(&old), Some(Cause::LoaderAdvice));
}

#[test]
fn what_stopped_a_forge_mod_comes_before_the_mod() {
    let pack = Pack::new().forge("example.jar", "example", "Example", &[]);
    let failed = |reason: &str| pack.report(&format!("\tMod File: E:\\game\\mods\\example.jar\n\tFailure message: Example (example) has failed to load correctly\n\tCaused by: {reason}\n"));
    assert_eq!(cause(&failed("java.io.IOException: No space left on device")), Some(Cause::DiskFull));
    let config = pack.game().join("config").join("example.toml");
    assert_eq!(cause(&failed(&format!("java.nio.file.AccessDeniedException: {}", config.display()))), Some(Cause::NoAccess));
    assert_eq!((cause(&failed("java.lang.NullPointerException")), subject(&failed("java.lang.NullPointerException"))), (Some(Cause::ModFailed), "Example"));
    for reason in ["Access is denied", "拒绝访问。", "Отказано в доступе"] {
        assert_eq!(subject(&failed(&format!("java.io.FileNotFoundException: {} ({reason})", config.display()))), "config/example.toml");
    }
    // The report blames the mod in general. The log says what was wrong.
    let report = "\tMod File: E:\\game\\mods\\example.jar\n\tFailure message: Example (example) has failed to load correctly\n";
    let log = "[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.io.IOException: No space left on device\n";
    assert_eq!(cause(&explained(find(&Evidence { report, log, ..Default::default() }, pack.game()))), Some(Cause::DiskFull));
    let locked = pack.report(&format!("ConfigLoadingException: Failed loading config file example-common.toml of type COMMON for modid example\nCaused by: java.nio.file.AccessDeniedException: {}\n", config.display()));
    assert_eq!(cause(&locked), Some(Cause::NoAccess));
}

#[test]
fn a_mixin_the_game_survived_did_not_end_it() {
    let pack = Pack::new().fabric("lithium.jar", "lithium", "Lithium", &["lithium.mixins.json"]);
    let log = |between: &str| format!("[12:00:00] [main/ERROR]: Mixin apply for mod lithium failed lithium.mixins.json:world.LevelMixin -> x: InvalidMixinException\n{between}[12:30:00] [Render thread/ERROR]: Unreported exception thrown!\njava.lang.NullPointerException: x\n\tat net.minecraft.class_310.method_1574(class_310.java:1)\n");
    assert_eq!(cause(&pack.log(&log(""))), Some(Cause::MixinFailed));
    assert_eq!(cause(&pack.log(&log("[12:00:20] [Render thread/INFO]: Sound engine started\n"))), None);
}

#[test]
fn a_log_cannot_ask_for_the_players_own_arguments() {
    let pack = Pack::new();
    let arguments = "-DserviceKey=private-value -Dorg.lwjgl.libname=own.dll -XX:+UseZGC";
    let run = |log: &str, output: &str| explained(find(&Evidence { log, output, jvm_arguments: arguments, ..Default::default() }, pack.game())).unwrap();
    let missing = run("[12:00:00] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.UnsatisfiedLinkError: Failed to locate library: serviceKey\n", "");
    assert_eq!((missing.cause, missing.subject.as_deref()), (Cause::NativeLibrary, Some("serviceKey")));
    assert_eq!(run("", "Unrecognized VM option 'serviceKey'\n").subject.as_deref(), Some("-XX:serviceKey"));
    let dump = Evidence { output: "Unrecognized VM option 'HeapDumpPath'\n", jvm_arguments: "-XX:HeapDumpPath=C:\\private\\dump.hprof", ..Default::default() };
    assert_eq!(find(&dump, pack.game()).unwrap().subject.as_deref(), Some("-XX:HeapDumpPath"));
    let typo = Evidence { output: "Unrecognized VM option 'UseZGCC'\n", jvm_arguments: "-XX:+UseZGCC", ..Default::default() };
    assert_eq!(find(&typo, pack.game()).unwrap().subject.as_deref(), Some("-XX:+UseZGCC"));
}

/// Prints what the rules say about a folder of real cases:
/// `VX_CRASH_CASES=<folder> cargo test real_cases -- --ignored --nocapture`.
/// A case is a folder with `log.txt` or `latest.log`, a crash report, `hs_err*` or `java-output*`, and optionally `mods`.
#[test]
#[ignore = "needs a folder of crash logs"]
fn real_cases() {
    let root = PathBuf::from(std::env::var("VX_CRASH_CASES").expect("VX_CRASH_CASES"));
    let mut cases: Vec<_> = std::fs::read_dir(root).unwrap().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    cases.sort();
    for case in cases {
        let read = |pick: &dyn Fn(&str) -> bool| std::fs::read_dir(&case).unwrap().flatten()
            .filter(|entry| pick(&entry.file_name().to_string_lossy())).find_map(|entry| std::fs::read(entry.path()).ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).replace("\r\n", "\n")).unwrap_or_default();
        let (report, log) = (read(&|name| name.starts_with("crash-")), read(&|name| name == "latest.log"));
        let (native, output) = (read(&|name| name.starts_with("hs_err")), read(&|name| name.starts_with("java-output")));
        let (args, game, loader) = (read(&|name| name == "jvm.txt"), read(&|name| name == "game.txt"), read(&|name| name == "loader.txt"));
        let native = native_excerpt(&native);
        let game = if game.is_empty() { case.clone() } else { PathBuf::from(game) };
        let found = explained(find(&Evidence { report: &report, log: &log, output: &output, native: &native, jvm_arguments: &args, loader: &loader }, &game));
        println!("{}\t{}", case.file_name().unwrap().to_string_lossy(), serde_json::to_string(&found).unwrap());
    }
}

#[test]
fn what_players_write_is_not_a_failure() {
    let pack = Pack::new();
    let calm: String = (0..12).map(|i| format!("[16:49:{:02}] [Render thread/INFO]: Created: 256x256x4 atlas {i}\n", i + 5)).collect();
    for said in [
        "[16:49:01] [Render thread/INFO]: [CHAT] <Aurora> Minecraft has crashed! OutOfMemoryError",
        "[16:49:01] [Render thread/INFO]: [System] [CHAT] Welcome!\nMinecraft has crashed! OutOfMemoryError",
        "[16:49:01] [Render thread/INFO] [minecraft/ChatComponent]: [CHAT] Game crashed! OutOfMemoryError",
        "[16:49:01] [Server thread/INFO]: <Aurora> Minecraft has crashed! OutOfMemoryError",
        "[16:49:01] [Server thread/INFO]: What to do when it crashes:\nMinecraft has crashed! OutOfMemoryError: Java heap space",
        "[16:49:01] [Server thread/INFO]: [Not Secure] <Aurora> Minecraft has crashed! OutOfMemoryError",
    ] {
        assert_eq!(cause(&pack.log(&format!("{said}\n{calm}"))), Some(Cause::NoError), "{said}");
        let real = "[16:50:00] [Render thread/ERROR]: Out of memory\njava.lang.OutOfMemoryError: Java heap space\n";
        assert_eq!(cause(&pack.log(&format!("{said}\n{calm}{real}"))), Some(Cause::HeapMemory), "{said}");
        // As the last thing in the log it says nothing about the end either.
        assert_eq!(cause(&pack.log(&format!("{calm}{said}\n"))), Some(Cause::NoError), "{said}");
    }
}

#[test]
fn a_failure_after_an_ordinary_server_line_counts() {
    let failure = "Failed loading config file example.toml of type COMMON for modid example\nCaused by: ParsingException: Not enough data available\n";
    for before in ["[12:00:00] [Server thread/INFO]: Saving chunks\nGame crashed!\n", "[12:00:00] [Render thread/INFO]: [CHAT] hello\n#@!@# Game crashed! #@!@#\n"] {
        assert_eq!(cause(&Pack::new().log(&format!("{before}{failure}"))), Some(Cause::BrokenConfig), "{before}");
    }
}

#[test]
fn what_leaves_the_launcher_has_no_value_of_an_argument() {
    let arguments = "-Xmx4G -Dservice.key=private-value-42 -Dfabric.debug.disableModIds=fabric-language-kotlin \"-javaagent:D:\\Aurora Files\\agent.jar=agent-secret\" --add-opens=java.base/java.lang=ALL-UNNAMED -Dfile.encoding=UTF-8";
    let values = ArgumentValues::of(arguments);
    let told = |text: &str| values.leave_out(text);
    assert_eq!(told("Unrecognized option: -Dservice.key=private-value-42\n"), "Unrecognized option: -Dservice.key\n");
    assert_eq!(told("Error opening zip file or JAR manifest missing : D:\\Aurora Files\\agent.jar\nnext"), "Error opening zip file or JAR manifest missing : …\nnext");
    assert_eq!(told("loaded D:\\Aurora Files\\agent.jar with private-value-42, refused agent-secret"), "loaded … with …, refused …");
    // Package names and short words are everywhere in a log and tell nothing.
    // The name says that even a short value is private.
    let short = ArgumentValues::of("-DserviceKey=K7p9Q2 -Dauth.enabled=true -Dfabric.gameVersion=1.20.1");
    assert_eq!(short.leave_out("key K7p9Q2 for 1.20.1 is true"), "key … for 1.20.1 is true");
    let missing = "- Install fabric-language-kotlin, any version.\n";
    assert_eq!(told(missing), missing);
    let trace = "\tat java.base/java.lang.Thread.run(Thread.java:1583) UTF-8 -Xmx4G\n";
    assert_eq!(told(trace), trace);
    // The player may have changed the arguments since.
    for (line, kept) in [
        ("Unrecognized option: --key=secret\n", "Unrecognized option: --key\n"),
        ("Improperly specified VM option 'HeapDumpPaths=D:\\Old\\x'\n", "Improperly specified VM option 'HeapDumpPaths'\n"),
    ] { assert_eq!(told(line), kept); }
}

#[test]
fn a_file_named_by_a_log_is_short_and_stays_in_the_game_folder() {
    let pack = Pack::new();
    let config = |name: &str| pack.report(&format!("ConfigLoadingException: Failed loading config file {name} of type COMMON for modid example\nCaused by: ParsingException: Not enough data available\n"));
    assert_eq!(config("aurora/client.toml").unwrap().file.as_deref(), Some("config/aurora/client.toml"));
    for name in ["../../outside.toml", "..\\outside.toml", "C:\\Windows\\win.ini", "/etc/passwd", "aurora/../../x.toml"] { assert_ne!(cause(&config(name)), Some(Cause::BrokenConfig), "{name}"); }
    let long = "a".repeat(5_000);
    let path = pack.game().join("config").join(&long);
    for found in [
        config(&format!("{long}.toml")),
        pack.report(&format!("java.nio.file.AccessDeniedException: {}\n", path.display())),
        pack.report(&format!("\tMod File: E:\\game\\mods\\{long}.jar\n\tFailure message: Example (example) has failed to load correctly\n")),
    ] {
        let found = found.unwrap();
        assert!(found.file.as_deref().is_some_and(|file| file.chars().count() <= 161), "{found:?}");
    }
}

#[test]
fn an_option_leaves_the_launcher_without_its_value() {
    let pack = Pack::new();
    let lost = "[12:00:00] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.UnsatisfiedLinkError: no lwjgl in java.library.path\n";
    let own = find(&Evidence { log: lost, jvm_arguments: "-Dorg.lwjgl.librarypath=D:\\Aurora\\Private", ..Default::default() }, pack.game()).unwrap();
    // The player sees what they wrote.
    assert_eq!(own.subject.as_deref(), Some("-Dorg.lwjgl.librarypath=D:\\Aurora\\Private"));
    assert_eq!(own.shared(&ArgumentValues::of("")).subject.as_deref(), Some("-Dorg.lwjgl.librarypath"));
    let option = |text: &str| Finding::about(Cause::JavaOption, text).shared(&ArgumentValues::of("")).subject.unwrap();
    for kept in ["-XX:MaxMetaspaceSize=96m", "-XX:+UseZGCC", "-Xmx512m"] { assert_eq!(option(kept), kept); }
    assert_eq!(option("-XX:HeapDumpPath=D:\\Aurora\\dump.hprof"), "-XX:HeapDumpPath");
    assert_eq!(option("-javaagent:D:\\Aurora\\agent.jar"), "-javaagent");
    // Other findings name what the log says.
    let found = Finding::about(Cause::ModFailed, "Aurora = Tools");
    assert_eq!(found.shared(&ArgumentValues::of("-Dname=Something")), found);
}

#[test]
fn the_last_words_of_any_thread_count() {
    let pack = Pack::new();
    let failure = "Exception in thread \"modloading-worker-0\" java.lang.RuntimeException: Failed loading config file example.toml of type COMMON for modid example\n\tat example.Config.load(Config.java:42)\n";
    assert_eq!(cause(&pack.log(failure)), Some(Cause::BrokenConfig));
    // The game went on, so a thread of its own was not what stopped it.
    let went_on = format!("[12:00:00] [main/INFO]: start\n{failure}{}", "[12:00:09] [Render thread/INFO]: Saving worlds\n".repeat(13));
    assert_ne!(cause(&pack.log(&went_on)), Some(Cause::BrokenConfig));
}
