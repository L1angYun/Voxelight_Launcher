fn valid_builtin_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// These are installed as they are (see `resources` in tauri.conf.json): updates read
/// the first, and the second is not a text file.
const SEPARATE_LICENSES: [&str; 2] =
    ["licenses/dependency-inventory.json", "licenses/fonts/MiSans/LICENSE.pdf"];

/// Every collected license in one text, each wording once with the packages it belongs
/// to. As files of their own they were over a thousand, copied again by every update.
fn joined_licenses(root: &std::path::Path) -> String {
    use std::collections::BTreeMap;
    let mut names = Vec::new();
    let mut folders = vec!["licenses".to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(root.join(&folder)).expect("licenses can be listed") {
            let entry = entry.expect("licenses can be listed");
            let name = format!("{folder}/{}", entry.file_name().to_str().expect("a plain file name"));
            if entry.file_type().expect("licenses can be listed").is_dir() {
                folders.push(name);
            } else if !SEPARATE_LICENSES.contains(&name.as_str()) {
                names.push(name);
            }
        }
    }
    names.sort();
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in names {
        let text = std::fs::read_to_string(root.join(&name))
            .unwrap_or_else(|error| panic!("{name} cannot be joined with the other licenses: {error}"));
        texts.entry(text.replace("\r\n", "\n").trim_end().to_owned()).or_default().push(name);
    }
    let mut texts: Vec<_> = texts.into_iter().collect();
    texts.sort_by(|a, b| a.1.cmp(&b.1));
    let line = "=".repeat(80);
    let mut joined = String::from(
        "Third-party licenses of Voxelight Launcher\n\n\
         Each text below applies to the packages named above it. The names are the files in\n\
         the licenses folder of the source code. See also THIRD_PARTY_NOTICES.md.\n",
    );
    for (text, names) in texts {
        joined.push_str(&format!("\n{line}\n{}\n{line}\n\n{text}\n", names.join("\n")));
    }
    joined
}

#[cfg(not(test))]
fn write_joined_licenses() {
    println!("cargo:rerun-if-changed=../licenses");
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let joined = joined_licenses(here.parent().expect("the project folder"));
    let target = here.join("gen/THIRD_PARTY_LICENSES.txt");
    // An untouched file does not make Cargo build again.
    if std::fs::read_to_string(&target).ok().as_deref() != Some(joined.as_str()) {
        std::fs::create_dir_all(here.join("gen")).expect("gen can be created");
        std::fs::write(&target, joined).expect("the joined licenses can be written");
    }
}

#[cfg(not(test))]
fn main() {
    write_joined_licenses();
    println!("cargo:rerun-if-env-changed=VOXELIGHT_MS_CLIENT_ID");
    match std::env::var("VOXELIGHT_MS_CLIENT_ID") {
        Ok(value) if !value.trim().is_empty() && !valid_builtin_uuid(value.trim()) => {
            panic!("VOXELIGHT_MS_CLIENT_ID is not a UUID")
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            panic!("VOXELIGHT_MS_CLIENT_ID is not a UUID")
        }
        _ => {}
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=app.manifest");
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    }
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new())
        .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}

#[cfg(test)]
mod tests {
    use super::{joined_licenses, valid_builtin_uuid};

    #[test]
    fn a_license_shared_by_packages_is_written_once() {
        let root = std::env::temp_dir().join(format!("vx-licenses-{}", std::process::id()));
        for (name, text) in [("a", "MIT\r\ntext\r\n"), ("b", "MIT\ntext\n"), ("c", "Zlib\n")] {
            std::fs::create_dir_all(root.join("licenses/cargo").join(name)).unwrap();
            std::fs::write(root.join("licenses/cargo").join(name).join("LICENSE"), text).unwrap();
        }
        std::fs::write(root.join("licenses/dependency-inventory.json"), "{}").unwrap();
        let joined = joined_licenses(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(joined.matches("MIT\ntext").count(), 1);
        assert!(joined.contains("\nlicenses/cargo/a/LICENSE\nlicenses/cargo/b/LICENSE\n"));
        assert!(joined.contains("\nlicenses/cargo/c/LICENSE\n"));
        assert!(!joined.contains("inventory"));
    }

    #[test]
    fn builtin_build_format_accepts_canonical_uuid_fixtures_only() {
        assert!(valid_builtin_uuid("11111111-1111-1111-1111-111111111111"));
        assert!(valid_builtin_uuid("22222222-2222-2222-2222-222222222222"));
        for invalid in [
            "",
            "not-a-uuid",
            "11111111111111111111111111111111",
            "11111111_1111-1111-1111-111111111111",
            "11111111-1111-1111-1111-11111111111g",
            "{11111111-1111-1111-1111-111111111111}",
        ] {
            assert!(!valid_builtin_uuid(invalid));
        }
    }
}
