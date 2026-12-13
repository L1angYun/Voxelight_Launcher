//! Complete version profiles: one JSON that holds the vanilla version and the
//! loader together, under a free name and without `inheritsFrom`. Several
//! launchers install versions this way. Such a profile is a root of its own,
//! not a damaged child of a vanilla version, and everything here reads it by
//! its content, never by which launcher wrote it.

use std::{collections::HashMap, io::Read, path::Path};

use serde_json::{json, Value};

use crate::{
    minecraft::{library_key, merge_metadata, required_java_major, rules_allow, valid_sha1},
    storage::{safe_join, validate_id},
};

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

/// A loader can add a modern argument list to a version that still keeps its
/// own arguments in the old text form. Both are needed.
fn join_argument_formats(profile: &mut Value) {
    let modern = json!({ "arguments": profile["arguments"] });
    let Some(added) = profile["arguments"]["game"].as_array().filter(|_| !has_vanilla_arguments(&modern)) else {
        return;
    };
    let Some(Ok(mut arguments)) = profile["minecraftArguments"].as_str().map(shell_words::split) else { return };
    arguments.extend(added.iter().filter_map(Value::as_str).map(str::to_owned));
    profile["arguments"]["game"] = json!(arguments);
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
    let mut archive = zip::ZipArchive::new(std::fs::File::open(client).ok()?).ok()?;
    let mut bytes = Vec::new();
    archive.by_name("version.json").ok()?.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    let version: Value = serde_json::from_slice(&bytes).ok()?;
    version["id"]
        .as_str()
        .filter(|version| validate_id(version).is_ok())
        .map(str::to_owned)
}

/// The Minecraft version in the complete version folder `id`, also when only
/// its JAR names it. A folder that is called like a release is that release,
/// and its JAR is not opened for the same answer.
pub(crate) fn contained_version(profile: &Value, root: &Path, id: &str) -> Option<String> {
    minecraft_version(profile).or_else(|| {
        if id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.') {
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
        .map(crate::loaders::version_numbers)
        .unwrap_or_default()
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
        assert!(is_complete(&profile));
        assert_eq!(parent(&profile, "My Forge"), None, "a complete profile was copied from that file");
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
        assert_eq!(normalized(merged.clone()), merged);
        // A modern list that is complete itself stays, and so does a child.
        profile["arguments"]["game"] = json!(["--username", "${auth_player_name}"]);
        assert_eq!(normalized(profile.clone()), profile);
        let child = json!({ "id": "Lite", "inheritsFrom": "1.12.2", "minecraftArguments": LEGACY,
            "arguments": { "game": ["--tweakClass", "liteloader.Tweaker"] } });
        assert_eq!(normalized(child.clone()), child);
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
