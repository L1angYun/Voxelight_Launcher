//! Complete version profiles: one JSON that holds the vanilla version and the
//! loader together, under a free name and without `inheritsFrom`. Several
//! launchers install versions this way. Such a profile is a root of its own,
//! not a damaged child of a vanilla version, and everything here reads it by
//! its content, never by which launcher wrote it.

use crate::{sources::valid_sha1, storage::{safe_join, validate_id}};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, io::Read, path::Path};

/// Every Minecraft version is started with the player's name, so an argument
/// list without it belongs to a loader that expects a vanilla parent.
fn has_vanilla_arguments(profile: &Value) -> bool {
    let names_player = |argument: &str| argument.contains("${auth_player_name}") || argument.contains("--username");
    profile["arguments"]["game"]
        .as_array()
        .is_some_and(|arguments| arguments.iter().filter_map(Value::as_str).any(names_player))
        || profile["minecraftArguments"].as_str().is_some_and(names_player)
}

/// A profile that has everything a launch needs. Inheriting from its old id
/// would make merge_metadata concatenate the complete argument list onto
/// itself.
pub(crate) fn is_complete(profile: &Value) -> bool {
    // Some children repeat all game arguments, even the asset index, but still need the parent's client and libraries.
    // Only a merged file says which client it holds.
    if profile["jar"].as_str().is_some_and(|jar| !jar.is_empty() && jar != profile["id"])
        && profile["downloads"]["client"].is_null() && profile["clientVersion"].is_null()
    {
        return false;
    }
    profile["mainClass"].as_str().is_some_and(|value| !value.trim().is_empty())
        && profile.get("inheritsFrom").is_none()
        && profile.get("libraries").and_then(Value::as_array).is_some()
        && has_vanilla_arguments(profile)
}

/// Other launchers write a complete profile in several ways. Every reader of a
/// version folder passes it through here first, so the rest of the launcher
/// knows one form. A child of another version stays as it is.
pub(crate) fn normalized(profile: Value) -> Value {
    if profile.get("inheritsFrom").is_some() {
        return profile;
    }
    let mut profile = if is_complete(&profile) { profile } else { from_patches(&profile).unwrap_or(profile) };
    if is_complete(&profile) {
        join_argument_formats(&mut profile);
        read_old_forge_libraries(&mut profile);
    }
    profile
}

/// The game and each loader as `patches`, with nothing at the top: the patches
/// applied one after the other, lowest priority first.
fn from_patches(profile: &Value) -> Option<Value> {
    let mut patches: Vec<&Value> = profile["patches"].as_array()?.iter().collect();
    patches.sort_by_key(|patch| patch["priority"].as_i64().unwrap_or(0));
    let mut merged = patches.first()?.as_object().map(|_| json!({}))?;
    for patch in patches {
        merged = merge_metadata(&merged, patch).ok()?;
        // The first patch owns the client, as a vanilla parent would.
        if merged.get("downloads").is_none() {
            if let Some(downloads) = patch.get("downloads") {
                merged["downloads"] = downloads.clone();
            }
        }
    }
    for key in ["version", "priority"] {
        merged.as_object_mut()?.remove(key);
    }
    for (key, value) in profile.as_object()? {
        if !value.is_null() && !matches!(key.as_str(), "libraries" | "arguments" | "minecraftArguments" | "mainClass") {
            merged[key] = value.clone();
        }
    }
    is_complete(&merged).then_some(merged)
}

/// A loader can add modern argument lists to a version that still keeps its
/// own arguments in the old text form. Both are needed.
fn join_argument_formats(profile: &mut Value) {
    let Some(Ok(legacy)) = profile["minecraftArguments"].as_str().map(shell_words::split) else { return };
    let modern = json!({ "arguments": profile["arguments"] });
    if has_vanilla_arguments(&modern) {
        return;
    }
    let joined = profile["arguments"]["game"].as_array().map(|added| {
        legacy.into_iter().map(Value::String).chain(added.iter().cloned()).collect::<Vec<_>>()
    });
    // Without a JVM array the launcher already supplies both defaults.
    if let Some(jvm) = profile.pointer_mut("/arguments/jvm").and_then(Value::as_array_mut) {
        let mut options = jvm.iter().filter(|arg| rules_allow(arg.get("rules"))).flat_map(|arg| {
            let value = arg.get("value").unwrap_or(arg);
            value.as_str().into_iter().chain(value.as_array().into_iter().flatten().filter_map(Value::as_str))
        });
        let mut defaults = Vec::new();
        if !options.clone().any(|arg| arg.starts_with("-Djava.library.path=")) {
            defaults.push(json!("-Djava.library.path=${natives_directory}"));
        }
        if !options.any(|arg| matches!(arg, "-cp" | "-classpath" | "--class-path") || arg.starts_with("--class-path=")) {
            defaults.extend([json!("-cp"), json!("${classpath}")]);
        }
        jvm.splice(..0, defaults);
    }
    let Some(joined) = joined else { return };
    profile["arguments"]["game"] = Value::Array(joined);
    if let Some(object) = profile.as_object_mut() {
        object.remove("minecraftArguments");
        object.remove("_launcherLegacyGameArguments");
    }
}

/// Forge installers up to 1.12.2 mark libraries only a server needs, keep
/// checksums under another name and use plain HTTP addresses.
fn read_old_forge_libraries(profile: &mut Value) {
    let Some(libraries) = profile["libraries"].as_array_mut() else { return };
    libraries.retain(|library| library["clientreq"].as_bool() != Some(false));
    for library in libraries {
        // The first checksum is the JAR's, the second is for its packed copy.
        let checksum = library["checksums"][0].as_str().filter(|hash| valid_sha1(hash)).map(str::to_owned);
        if let Some(checksum) = checksum.filter(|_| library.get("sha1").is_none() && library.get("downloads").is_none()) {
            library["sha1"] = checksum.into();
        }
        if let Some(address) = library["url"].as_str().and_then(|url| url.strip_prefix("http://")) {
            library["url"] = format!("https://{address}").into();
        }
    }
}

/// The Minecraft version a complete profile says it contains. `None` for a
/// profile that inherits, is incomplete, or does not say.
pub(crate) fn minecraft_version(profile: &Value) -> Option<String> {
    if !is_complete(profile) {
        return None;
    }
    let recorded = profile["clientVersion"].as_str().or_else(|| {
        profile["patches"]
            .as_array()?
            .iter()
            .find(|patch| patch["id"] == "game")?["version"]
            .as_str()
    });
    let argument = || {
        let arguments = profile["arguments"]["game"].as_array()?;
        let name = arguments.iter().position(|value| value == "--fml.mcVersion")?;
        arguments.get(name + 1)?.as_str()
    };
    let library = || {
        profile["libraries"].as_array()?.iter().find_map(|library| {
            let name = library["name"].as_str()?;
            if let Some(version) = name.strip_prefix("net.fabricmc:intermediary:") {
                return version.split([':', '@']).next();
            }
            // "1.12.2-14.23.5.2847" and "1.12.2_HD_U_G5".
            let (build, separator) = ["net.minecraftforge:forge:", "net.minecraftforge:fmlloader:"]
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix))
                .map(|build| (build, '-'))
                .or_else(|| name.strip_prefix("optifine:OptiFine:").map(|build| (build, '_')))?;
            build.split_once(separator).map(|(version, _)| version)
        })
    };
    recorded
        .or_else(argument)
        .or_else(library)
        .filter(|version| validate_id(version).is_ok())
        .map(str::to_owned)
}

/// The version the client JAR names itself (Minecraft 1.14 and later), for a
/// complete profile that does not say which version it contains.
pub(crate) fn client_version(profile: &Value, client: &Path) -> Option<String> {
    if !is_complete(profile) {
        return None;
    }
    let version = read_client_version(std::fs::File::open(client).ok()?)?;
    version["id"]
        .as_str()
        .filter(|version| validate_id(version).is_ok())
        .map(str::to_owned)
}

pub(crate) fn read_client_version(file: std::fs::File) -> Option<Value> {
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut bytes = Vec::new();
    archive.by_name("version.json").ok()?.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The Minecraft version in the complete version folder `id`, also when only
/// its JAR names it. Skip the JAR for ordinary numbered vanilla releases.
pub(crate) fn contained_version(profile: &Value, root: &Path, id: &str) -> Option<String> {
    minecraft_version(profile).or_else(|| {
        if id.contains('.') && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
            && supported_main_class(profile)
        {
            return None;
        }
        client_version(profile, &safe_join(root, &format!("versions/{id}/{id}.jar")).ok()?)
    })
}

/// The version whose profile `profile` continues, if any. A complete profile
/// has none: a `jar` in it only names the file it was copied from.
pub(crate) fn parent<'a>(profile: &'a Value, id: &str) -> Option<&'a str> {
    profile["inheritsFrom"].as_str().or_else(|| {
        profile["jar"]
            .as_str()
            .filter(|jar| *jar != id && minecraft_version(profile).is_none())
    })
}

/// The launch metadata of a complete profile. Mojang's own profile of the
/// version it contains decides the client, assets, logging and Java; the
/// loader, its libraries and the arguments are the profile's own.
pub(crate) fn with_official(mut profile: Value, official: &Value) -> Value {
    for key in ["downloads", "assetIndex", "assets", "logging"] {
        if let Some(value) = official.get(key) {
            profile[key] = value.clone();
        }
    }
    if let Some(java) = official.get("javaVersion") {
        if required_java_major(&profile) <= required_java_major(official) {
            profile["javaVersion"] = java.clone();
        }
    }
    // Old Forge lists the native classifier without its download. Keep the profile's rules and exclusions.
    if let (Some(libraries), Some(vanilla)) = (profile["libraries"].as_array_mut(), official["libraries"].as_array()) {
        for library in libraries {
            let Some(native) = library["natives"]["windows"].as_str() else { continue };
            let key = native.replace("${arch}", "64");
            if !library["downloads"]["classifiers"][&key].is_null() { continue }
            let Some(name) = library["name"].as_str() else { continue };
            let Some(source) = vanilla.iter().find(|entry| {
                entry["name"] == name && rules_allow(entry.get("rules")) && entry["downloads"]["classifiers"][&key].is_object()
            }) else { continue };
            let classifiers = &library["downloads"]["classifiers"];
            if (library["downloads"].is_null() || library["downloads"].is_object())
                && (classifiers.is_null() || classifiers.is_object())
            {
                library["downloads"]["classifiers"][&key] = source["downloads"]["classifiers"][&key].clone();
            }
        }
    }
    with_newest_libraries(profile)
}

/// A merged library list can keep both the vanilla and the loader's version of
/// one library. Two on the classpath break loaders (Fabric refuses duplicate
/// ASM classes), so only the newest stays. Entries of the same version stay:
/// older profiles list the JAR and its natives separately.
pub(crate) fn with_newest_libraries(mut profile: Value) -> Value {
    let Some(libraries) = profile["libraries"].as_array_mut() else { return profile };
    let mut newest: HashMap<String, Vec<u64>> = HashMap::new();
    for library in libraries.iter().filter(|library| rules_allow(library.get("rules"))) {
        let version = library_version(library);
        newest
            .entry(library_key(library))
            .and_modify(|newest| {
                if version > *newest {
                    newest.clone_from(&version);
                }
            })
            .or_insert(version);
    }
    libraries.retain(|library| {
        !rules_allow(library.get("rules"))
            || newest.get(&library_key(library)).is_none_or(|newest| library_version(library) == *newest)
    });
    profile
}

fn library_version(library: &Value) -> Vec<u64> {
    library["name"]
        .as_str()
        .and_then(|name| name.split(':').nth(2))
        .map(version_numbers)
        .unwrap_or_default()
}

pub(crate) fn supported_main_class(metadata: &Value) -> bool {
    matches!(
        metadata["mainClass"].as_str(),
        Some("net.minecraft.client.main.Main" | "net.minecraft.client.Minecraft")
    )
}

pub(crate) fn valid_main_class(metadata: &Value) -> bool {
    metadata["mainClass"].as_str().is_some_and(|name| {
        !name.is_empty()
            && name.len() < 256
            && name.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
            })
    })
}

pub(crate) fn library_key(library: &Value) -> String {
    let name = library["name"].as_str().unwrap_or_default();
    let (coordinate, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<_> = coordinate.split(':').collect();
    if parts.len() >= 3 {
        format!(
            "{}:{}:{}@{}",
            parts[0],
            parts[1],
            parts.get(3).copied().unwrap_or(""),
            extension
        )
    } else {
        name.into()
    }
}

/// Merge parent -> child while retaining Mojang's client download definition.
/// Child libraries override the same group/artifact/classifier independent of version.
pub(crate) fn merge_metadata(parent: &Value, child: &Value) -> Result<Value, String> {
    let mut merged = parent
        .as_object()
        .ok_or("父版本元数据不是 JSON 对象")?
        .clone();
    let child_object = child.as_object().ok_or("子版本元数据不是 JSON 对象")?;
    for (key, value) in child_object {
        if key == "javaVersion" && required_java_major(child) <= required_java_major(parent) {
            continue;
        }
        if !matches!(
            key.as_str(),
            "inheritsFrom"
                | "libraries"
                | "arguments"
                | "downloads"
                | "_launcherClientId"
                | "_launcherBaseId"
        ) {
            merged.insert(key.clone(), value.clone());
        }
    }
    let mut libraries: Vec<Value> = child["libraries"].as_array().cloned().unwrap_or_default();
    let overrides: HashSet<_> = libraries.iter().map(library_key).collect();
    libraries.extend(
        parent["libraries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|library| !overrides.contains(&library_key(library)))
            .cloned(),
    );
    merged.insert("libraries".into(), Value::Array(libraries));
    let mut arguments = parent["arguments"].as_object().cloned().unwrap_or_default();
    if let Some(child_arguments) = child["arguments"].as_object() {
        // Modern arrays extend the implicit arguments of a legacy parent.
        if arguments.is_empty() && !child["minecraftArguments"].is_string() {
            if let Some(legacy) = parent["minecraftArguments"].as_str() {
                let game = shell_words::split(legacy).map_err(|e| e.to_string())?;
                arguments.insert("game".into(), json!(game));
                arguments.insert("jvm".into(), json!([
                    "-Djava.library.path=${natives_directory}", "-cp", "${classpath}"
                ]));
                merged.remove("_launcherLegacyGameArguments");
            }
        }
        for (kind, values) in child_arguments {
            let mut inherited = arguments
                .get(kind)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            inherited.extend(
                values
                    .as_array()
                    .ok_or("继承启动参数必须为数组")?
                    .iter()
                    .cloned(),
            );
            arguments.insert(kind.clone(), Value::Array(inherited));
        }
    }
    if !arguments.is_empty() {
        merged.insert("arguments".into(), Value::Object(arguments));
    }
    // Some Forge generations retain minecraftArguments although their vanilla
    // parent already has arguments.game. In that case the child is the complete
    // game-argument list; choosing the parent's array drops Forge's tweak/FML flags.
    if let Some(legacy) = child.get("minecraftArguments").and_then(Value::as_str) {
        merged.insert("_launcherLegacyGameArguments".into(), legacy.into());
    }
    merged.remove("inheritsFrom");
    Ok(Value::Object(merged))
}

/// `minecraft` is the vanilla version inside the last profile when that one is
/// a complete profile under another name; otherwise the last profile is it.
pub(crate) fn merge_chain(mut chain: Vec<Value>, minecraft: Option<String>) -> Result<Value, String> {
    let base = chain.pop().ok_or("版本继承链为空")?;
    let client_id = base["id"].as_str().ok_or("原版元数据缺少 ID")?.to_owned();
    let mut metadata = base;
    for child in chain.into_iter().rev() {
        metadata = merge_metadata(&metadata, &child)?;
    }
    metadata["_launcherBaseId"] = minecraft.unwrap_or_else(|| client_id.clone()).into();
    metadata["_launcherClientId"] = client_id.into();
    Ok(metadata)
}

pub fn rules_allow(rules: Option<&Value>) -> bool {
    rules_allow_feature(rules, None)
}

pub(crate) fn rules_allow_feature(rules: Option<&Value>, enabled: Option<&str>) -> bool {
    let Some(rules) = rules.and_then(Value::as_array) else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let mut allow = false;
    for rule in rules {
        let os = &rule["os"];
        if let Some(name) = os["name"].as_str() {
            if name != "windows" {
                continue;
            }
        }
        if let Some(arch) = os["arch"].as_str() {
            if !matches!(arch, "x86_64" | "amd64" | "x64") {
                continue;
            }
        }
        if let Some(pattern) = os["version"].as_str() {
            if !regex::Regex::new(pattern).is_ok_and(|re| re.is_match("10.0")) {
                continue;
            }
        }
        if let Some(features) = rule["features"].as_object() {
            if features
                .iter()
                .any(|(name, wanted)| wanted.as_bool() != Some(enabled == Some(name.as_str())))
            {
                continue;
            }
        }
        allow = rule["action"].as_str() == Some("allow");
    }
    allow
}

pub(crate) fn required_java_major(metadata: &Value) -> u32 {
    metadata["javaVersion"]["majorVersion"]
        .as_u64()
        .and_then(|major| u32::try_from(major).ok())
        .filter(|major| *major != 0)
        .unwrap_or(8)
}

pub(crate) fn version_numbers(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(profile: &Value) -> Vec<&str> {
        profile["libraries"].as_array().unwrap().iter().map(|library| library["name"].as_str().unwrap()).collect()
    }

    const LEGACY: &str = "--username ${auth_player_name} --gameDir ${game_directory}";

    #[test]
    fn a_loader_child_that_only_names_a_jar_keeps_its_parent() {
        let mut profile = json!({
            "id": "My Forge", "jar": "1.19.2", "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": { "game": ["--launchTarget", "forgeclient", "--fml.mcVersion", "1.19.2"] },
            "libraries": [{ "name": "net.minecraftforge:fmlloader:1.19.2-43.5.2" }],
        });
        assert!(!is_complete(&profile), "the vanilla arguments are missing");
        assert_eq!(parent(&profile, "My Forge"), Some("1.19.2"));
        profile["arguments"]["game"].as_array_mut().unwrap().extend([json!("--username"), json!("${auth_player_name}")]);
        profile["assetIndex"] = json!({ "id": "1.19" });
        assert!(!is_complete(&profile), "the client and the vanilla libraries are still the parent's");
        assert_eq!(parent(&profile, "My Forge"), Some("1.19.2"));
        profile["downloads"] = json!({ "client": { "sha1": "x" } });
        assert!(is_complete(&profile));
        assert_eq!(parent(&profile, "My Forge"), None, "a complete profile was copied from that file");
    }

    #[test]
    fn legacy_forge_arguments_do_not_replace_the_jar_parent() {
        let profile = normalized(json!({
            "id": "Forge", "jar": "1.8.9", "mainClass": "net.minecraft.launchwrapper.Launch",
            "minecraftArguments": format!("{LEGACY} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"),
            "libraries": [{ "name": "net.minecraftforge:forge:1.8.9-11.15.1.2318-1.8.9" }]
        }));
        assert_eq!(parent(&profile, "Forge"), Some("1.8.9"));
        assert!(!is_complete(&profile));
        assert_eq!(minecraft_version(&profile), None);
    }

    #[test]
    fn a_profile_kept_only_as_patches_is_read_as_one() {
        let profile = normalized(json!({
            "id": "Pack", "jar": "Pack", "root": true,
            "patches": [
                { "id": "fabric", "version": "0.15.11", "priority": 30000, "mainClass": "loader.Main",
                  "arguments": { "game": ["--loader"] }, "libraries": [{ "name": "org.ow2.asm:asm:9.6" }] },
                { "id": "game", "version": "1.20.4", "priority": 0, "mainClass": "net.minecraft.client.main.Main",
                  "arguments": { "game": ["--username", "${auth_player_name}"] },
                  "downloads": { "client": { "sha1": "x" } }, "libraries": [{ "name": "com.mojang:logging:1.1.1" }] },
            ],
        }));
        assert!(is_complete(&profile));
        assert_eq!(profile["id"], "Pack");
        assert_eq!(profile["mainClass"], "loader.Main");
        assert_eq!(profile["arguments"]["game"], json!(["--username", "${auth_player_name}", "--loader"]));
        assert_eq!(names(&profile), ["org.ow2.asm:asm:9.6", "com.mojang:logging:1.1.1"]);
        assert_eq!(profile["downloads"]["client"]["sha1"], "x");
        assert_eq!(minecraft_version(&profile).as_deref(), Some("1.20.4"));

        // A profile that is already whole is not merged with its patches again.
        let whole = normalized(profile.clone());
        assert_eq!(whole, profile);
    }

    #[test]
    fn arguments_in_both_formats_become_one_list() {
        let legacy_then_tweaker = json!([
            "--username", "${auth_player_name}", "--gameDir", "${game_directory}", "--tweakClass", "liteloader.Tweaker"
        ]);
        let mut profile = json!({
            "id": "Lite", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
            "minecraftArguments": LEGACY, "arguments": { "game": ["--tweakClass", "liteloader.Tweaker"] },
        });
        let merged = normalized(profile.clone());
        assert_eq!(merged["arguments"]["game"], legacy_then_tweaker);
        assert!(merged["arguments"].get("jvm").is_none());
        assert_eq!(normalized(merged.clone()), merged);
        // A modern list that is complete itself stays, and so does a child.
        profile["arguments"]["game"] = json!(["--username", "${auth_player_name}"]);
        assert_eq!(normalized(profile.clone()), profile);
        let child = json!({ "id": "Lite", "inheritsFrom": "1.12.2", "minecraftArguments": LEGACY,
            "arguments": { "game": ["--tweakClass", "liteloader.Tweaker"] } });
        assert_eq!(normalized(child.clone()), child);
    }

    #[test]
    fn legacy_arguments_keep_conditional_game_options() {
        let tweak = json!({
            "rules": [{ "action": "allow", "os": { "name": "windows" } }],
            "value": ["--tweakClass", "liteloader.Tweaker"]
        });
        let profile = normalized(json!({
            "id": "Lite", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
            "minecraftArguments": LEGACY, "arguments": { "game": [tweak, "--extra"] }
        }));
        assert_eq!(profile["arguments"]["game"], json!([
            "--username", "${auth_player_name}", "--gameDir", "${game_directory}", tweak, "--extra"
        ]));
    }

    #[test]
    fn mixed_arguments_keep_only_missing_implicit_jvm_options() {
        let natives = "-Djava.library.path=${natives_directory}";
        let windows = json!({
            "rules": [{ "action": "allow", "os": { "name": "windows" } }],
            "value": ["-classpath", "custom.jar"]
        });
        let linux = json!({
            "rules": [{ "action": "allow", "os": { "name": "linux" } }],
            "value": "-Djava.library.path=/custom"
        });
        for (added, expected) in [
            (json!([]), json!([natives, "-cp", "${classpath}"])),
            (json!(["-Dextra=true"]), json!([natives, "-cp", "${classpath}", "-Dextra=true"])),
            (json!(["-Djava.library.path=bin"]), json!(["-cp", "${classpath}", "-Djava.library.path=bin"])),
            (json!([windows, linux]), json!([natives, windows, linux])),
            (json!([natives, "-cp", "${classpath}"]), json!([natives, "-cp", "${classpath}"])),
        ] {
            let profile = normalized(json!({
                "id": "Lite", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
                "minecraftArguments": LEGACY, "arguments": { "game": ["--extra"], "jvm": added }
            }));
            assert_eq!(profile["arguments"]["jvm"], expected, "{added}");
            assert_eq!(normalized(profile.clone()), profile);
            // The same without a modern game list: the old text stays as it is.
            let profile = normalized(json!({
                "id": "Lite", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
                "minecraftArguments": LEGACY, "arguments": { "jvm": added }
            }));
            assert_eq!(profile["arguments"], json!({ "jvm": expected }), "{added}");
            assert_eq!(profile["minecraftArguments"], LEGACY);
            assert_eq!(normalized(profile.clone()), profile);
        }
    }

    #[test]
    fn legacy_natives_use_the_matching_official_classifier() {
        let name = "org.lwjgl.lwjgl:lwjgl-platform:2.9.1";
        let rules = json!([{ "action": "allow", "os": { "name": "windows" } }]);
        let extract = json!({ "exclude": ["META-INF/"] });
        let profile = json!({ "libraries": [
            { "name": name, "natives": { "windows": "natives-windows" }, "rules": rules, "extract": extract,
              "downloads": { "classifiers": { "natives-linux": { "path": "linux.jar" } } } }
        ] });
        let classifier = json!({ "path": "lwjgl-platform-2.9.1-natives-windows.jar", "url": "",
            "sha1": "0123456789abcdef0123456789abcdef01234567" });
        let official = json!({ "libraries": [
            { "name": "org.lwjgl.lwjgl:lwjgl-platform:2.8.0", "downloads": { "classifiers": { "natives-windows": {} } } },
            { "name": name, "downloads": { "classifiers": { "natives-windows": classifier } } }
        ] });
        let merged = with_official(profile, &official);
        let library = &merged["libraries"][0];
        assert_eq!(crate::game_libraries::native_classifier(library).unwrap(), Some(&classifier));
        assert_eq!(library["downloads"]["classifiers"]["natives-linux"]["path"], "linux.jar");
        assert_eq!(library["rules"], rules);
        assert_eq!(library["extract"], extract);
    }

    #[test]
    fn library_entries_of_old_forge_installers_are_read_like_our_own_install() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let profile = normalized(json!({
            "id": "Forge", "mainClass": "net.minecraft.launchwrapper.Launch", "minecraftArguments": LEGACY,
            "libraries": [
                { "name": "jline:jline:2.13", "clientreq": false, "serverreq": true },
                { "name": "org.scala-lang:scala-xml:1.0", "url": "http://maven.minecraftforge.net/", "checksums": [sha, "packed"] },
                { "name": "lzma:lzma:0.0.1", "checksums": ["not a checksum"] },
            ],
        }));
        assert_eq!(names(&profile), ["org.scala-lang:scala-xml:1.0", "lzma:lzma:0.0.1"], "jline is for servers");
        assert_eq!(profile["libraries"][0]["sha1"], sha);
        assert_eq!(profile["libraries"][0]["url"], "https://maven.minecraftforge.net/");
        assert!(profile["libraries"][1].get("sha1").is_none());
    }

    #[test]
    fn a_library_coordinate_names_the_minecraft_version() {
        for (library, expected) in [
            ("net.fabricmc:intermediary:1.20.4", Some("1.20.4")),
            ("net.fabricmc:intermediary:1.20.4@jar", Some("1.20.4")),
            ("org.quiltmc:hashed:1.20.4", None),
            ("net.minecraftforge:forge:1.12.2-14.23.5.2847", Some("1.12.2")),
            ("net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10:universal", Some("1.7.10")),
            ("net.minecraftforge:fmlloader:1.20.1-47.4.21", Some("1.20.1")),
            // Before 1.6.4 the coordinate has only Forge's own number.
            ("net.minecraftforge:minecraftforge:9.11.1.1345", None),
            ("optifine:OptiFine:1.12.2_HD_U_G5", Some("1.12.2")),
            ("com.example:forge:1.12.2-1", None),
        ] {
            let profile = json!({
                "id": "Any", "mainClass": "loader.Main", "minecraftArguments": LEGACY, "libraries": [{ "name": library }],
            });
            assert_eq!(minecraft_version(&profile).as_deref(), expected, "{library}");
        }
    }

    #[test]
    fn only_the_newest_version_of_a_library_stays() {
        let linux = json!([{ "action": "allow", "os": { "name": "linux" } }]);
        let profile = with_newest_libraries(json!({ "libraries": [
            { "name": "org.ow2.asm:asm:9.6" },
            { "name": "net.java.dev.jna:jna:5.12.1" },
            { "name": "org.ow2.asm:asm:9.10.1" },
            { "name": "net.java.dev.jna:jna:5.10.0" },
            // Another classifier is another file, and a library for another
            // system decides nothing here.
            { "name": "org.lwjgl:lwjgl:3.3.2" },
            { "name": "org.lwjgl:lwjgl:3.3.1:natives-windows" },
            { "name": "org.lwjgl:lwjgl:3.4.0", "rules": linux },
            // The JAR and its natives are two entries of one version.
            { "name": "com.mojang:text2speech:1.11.3" },
            { "name": "com.mojang:text2speech:1.11.3", "natives": { "windows": "natives-windows" } },
        ]}));
        assert_eq!(names(&profile), [
            "net.java.dev.jna:jna:5.12.1",
            "org.ow2.asm:asm:9.10.1",
            "org.lwjgl:lwjgl:3.3.2",
            "org.lwjgl:lwjgl:3.3.1:natives-windows",
            "org.lwjgl:lwjgl:3.4.0",
            "com.mojang:text2speech:1.11.3",
            "com.mojang:text2speech:1.11.3",
        ]);
    }

    #[test]
    fn a_profile_that_inherits_or_is_incomplete_names_no_version() {
        let complete = json!({
            "id": "Pack", "clientVersion": "1.20.4", "jar": "Other",
            "downloads": { "client": { "url": "client.jar" } },
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [], "arguments": { "game": ["--username"] }
        });
        assert_eq!(minecraft_version(&complete).as_deref(), Some("1.20.4"));
        assert_eq!(parent(&complete, "Pack"), None, "its jar names a file, not a parent");

        let mut inherits = complete.clone();
        inherits["inheritsFrom"] = json!("1.20.1");
        assert_eq!(minecraft_version(&inherits), None);
        assert_eq!(parent(&inherits, "Pack"), Some("1.20.1"));

        let mut incomplete = complete.clone();
        incomplete.as_object_mut().unwrap().remove("arguments");
        assert_eq!(minecraft_version(&incomplete), None);
        assert_eq!(parent(&incomplete, "Pack"), Some("Other"));
    }

    #[test]
    fn a_numeric_loader_folder_can_take_its_version_from_the_client() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("numeric-version-{}", uuid::Uuid::new_v4()));
        let folder = root.join("versions/42");
        std::fs::create_dir_all(&folder).unwrap();
        let mut jar = zip::ZipWriter::new(std::fs::File::create(folder.join("42.jar")).unwrap());
        jar.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut jar, br#"{"id":"1.20.4"}"#).unwrap();
        jar.finish().unwrap();
        let mut profile = json!({
            "id": "42", "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }], "arguments": { "game": ["--username"] }
        });
        let version = contained_version(&profile, &root, "42");
        profile["mainClass"] = json!("net.minecraft.client.main.Main");
        profile["libraries"] = json!([]);
        let vanilla = contained_version(&profile, &root, "42");
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(version.as_deref(), Some("1.20.4"));
        assert_eq!(vanilla.as_deref(), Some("1.20.4"));
    }

    #[test]
    fn the_official_profile_decides_client_assets_logging_and_java() {
        let official = json!({
            "downloads": { "client": { "sha1": "official" } }, "assetIndex": { "id": "12" },
            "assets": "12", "logging": { "client": "official" }, "javaVersion": { "majorVersion": 17 }
        });
        let merged = with_official(json!({
            "mainClass": "loader.Main", "downloads": { "client": { "sha1": "other" } },
            "assetIndex": { "id": "other" }, "logging": { "client": "other" }, "libraries": []
        }), &official);
        for key in ["downloads", "assetIndex", "assets", "logging", "javaVersion"] {
            assert_eq!(merged[key], official[key], "{key}");
        }
        assert_eq!(merged["mainClass"], "loader.Main");
        // A loader may ask for a newer Java than the version itself.
        let newer = with_official(
            json!({ "javaVersion": { "majorVersion": 21 }, "libraries": [] }), &official,
        );
        assert_eq!(newer["javaVersion"]["majorVersion"], 21);
    }
}
