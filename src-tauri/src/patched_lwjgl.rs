//! Bundled Windows x64 core libraries. Keep the pins independent of hashes.json
//! so a change to the manifest or a binary cannot silently change launch policy.
use crate::{
    instances::{sha256, sha256_bytes, validate_absolute_syntax},
    storage::{display_profile_path, safe_join, to_process_path, LauncherState},
};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "patched-lwjgl";

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Build {
    pub version: &'static str,
    pub minecraft: &'static [&'static str],
    pub original_sha256: &'static str,
    pub patched_sha256: &'static str,
    #[serde(skip)]
    pub core_sha1: &'static str,
    #[serde(skip)]
    pub natives_sha1: &'static str,
    #[serde(skip)]
    pub entry: &'static str,
    #[serde(skip)]
    pub original_size: u64,
    #[serde(skip)]
    pub bytes: &'static [u8],
}

pub(crate) static BUILDS: &[Build] = &[
    Build {
        version: "3.2.1",
        minecraft: &["1.14", "1.14.1", "1.14.2"],
        core_sha1: "2bb514e444994c6fece99a21f76e0c90438e377f",
        natives_sha1: "e799d06b8969db0610e68776e0eff4b6191098bd",
        entry: "lwjgl.dll",
        original_size: 389120,
        original_sha256: "9e5ba709813b0dba6f4d7c799bbed35a67b8dcec3a27be897affbdc12744aad7",
        patched_sha256: "9698279d19f8926b83b3dcc8d28ddccbab1e9e95e6ed0fd1340da96fb17b444a",
        bytes: include_bytes!("../../third-party/lwjgl/windows-x64/3.2.1/lwjgl.dll"),
    },
    Build {
        version: "3.2.2",
        minecraft: &[
            "1.14.3", "1.14.4", "1.15", "1.15.1", "1.15.2", "1.16", "1.16.1", "1.16.2", "1.16.3", "1.16.4",
            "1.16.5", "1.17", "1.17.1", "1.18", "1.18.1", "1.18.2",
        ],
        core_sha1: "8ad6294407e15780b43e84929c40e4c5e997972e",
        natives_sha1: "05359f3aa50d36352815fc662ea73e1c00d22170",
        entry: "lwjgl.dll",
        original_size: 449536,
        original_sha256: "207fcf6f27e60600772d202f52ba00edcd085048da30523d3ac03092dd30f873",
        patched_sha256: "026011e7eee28439773bbefa4bdc6976b159c8d691dfca9cf21742fcec6299ea",
        bytes: include_bytes!("../../third-party/lwjgl/windows-x64/3.2.2/lwjgl.dll"),
    },
    Build {
        version: "3.3.1",
        minecraft: &["1.19", "1.19.1", "1.19.2", "1.19.3", "1.19.4", "1.20", "1.20.1"],
        core_sha1: "ae58664f88e18a9bb2c77b063833ca7aaec484cb",
        natives_sha1: "0036c37f16ab611b3aa11f3bcf80b1d509b4ce6b",
        entry: "windows/x64/org/lwjgl/lwjgl.dll",
        original_size: 457216,
        original_sha256: "1cbc8a197aea7eee710735a57a8cae6c0953ad1fe2cb6e17c2e5afebeb93b5ec",
        patched_sha256: "e8d8f305a1c302876306301ce82a4b406945bfb35da198e76e7122d4963a562b",
        bytes: include_bytes!("../../third-party/lwjgl/windows-x64/3.3.1/lwjgl.dll"),
    },
    Build {
        version: "3.3.2",
        minecraft: &["1.20.2", "1.20.3", "1.20.4"],
        core_sha1: "4421d94af68e35dcaa31737a6fc59136a1e61b94",
        natives_sha1: "a55169ced70ffcd15f2162daf4a9c968578f6cd5",
        entry: "windows/x64/org/lwjgl/lwjgl.dll",
        original_size: 476672,
        original_sha256: "4cab9ece5a2c7ec73a4ddb1c6980c5acb337aeccc470858c632bc23bfb26a698",
        patched_sha256: "a2ac6bd68c9b2b8af3a69186316efe7f7ad9a1485e1c345f8d6d27a914b2318d",
        bytes: include_bytes!("../../third-party/lwjgl/windows-x64/3.3.2/lwjgl.dll"),
    },
    Build {
        version: "3.3.3",
        minecraft: &[
            "1.20.5", "1.20.6", "1.21", "1.21.1", "1.21.2", "1.21.3", "1.21.4", "1.21.5", "1.21.6", "1.21.7",
            "1.21.8", "1.21.9", "1.21.10", "1.21.11",
        ],
        core_sha1: "29589b5f87ed335a6c7e7ee6a5775f81f97ecb84",
        natives_sha1: "a5ed18a2b82fc91b81f40d717cb1f64c9dcb0540",
        entry: "windows/x64/org/lwjgl/lwjgl.dll",
        original_size: 479232,
        original_sha256: "a39adf52947fafd954c2a86ce031abb8c59825f7ee50337ac8c41e4280abe82d",
        patched_sha256: "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149",
        bytes: include_bytes!("../../third-party/lwjgl/windows-x64/3.3.3/lwjgl.dll"),
    },
];

pub(crate) fn source_url() -> String {
    concat!(env!("CARGO_PKG_REPOSITORY"), "/tree/main/third-party/lwjgl").to_owned()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PatchedLwjglInfo {
    data_folder: String,
    source_url: String,
    versions: &'static [Build],
}

fn info(data_dir: &Path) -> PatchedLwjglInfo {
    PatchedLwjglInfo {
        data_folder: display_profile_path(&data_dir.join(DIRECTORY)),
        source_url: source_url(),
        versions: BUILDS,
    }
}

#[tauri::command]
pub(crate) fn get_patched_lwjgl_info(
    state: tauri::State<'_, std::sync::Arc<LauncherState>>,
) -> PatchedLwjglInfo {
    info(&state.data_dir)
}

const LICENSES: &[(&str, &[u8])] = &[
    (
        "LICENSE.md",
        include_bytes!("../../third-party/lwjgl/licenses/LICENSE.md"),
    ),
    (
        "libffi_license.txt",
        include_bytes!("../../third-party/lwjgl/licenses/libffi_license.txt"),
    ),
    (
        "dyncall_license.txt",
        include_bytes!("../../third-party/lwjgl/licenses/dyncall_license.txt"),
    ),
];

/// Publish a complete sibling. Never truncate an in-use DLL or a stale hard link.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp)?;
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn ensure_file(folder: &Path, name: &str, bytes: &[u8], digest: &str) -> Result<PathBuf, String> {
    let path = safe_join(folder, name)?;
    let matches = || match fs::metadata(&path) {
        Ok(meta) if !meta.is_file() => Err(format!("{name} is not a file")),
        Ok(meta) => Ok(meta.len() == bytes.len() as u64 && sha256(&path)? == digest),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot check {name}: {error}")),
    };
    if !matches()? {
        replace(&path, bytes).map_err(|error| format!("cannot install {name}: {error}"))?;
        if !matches()? {
            return Err(format!("{name} SHA-256 mismatch after repair"));
        }
    }
    Ok(path)
}

pub(crate) fn prepare(data_dir: &Path, build: &Build) -> Result<PathBuf, String> {
    let root = to_process_path(data_dir)?;
    validate_absolute_syntax(&root)?;
    let folder = safe_join(&root, &format!("{DIRECTORY}/{}", build.version))?;
    fs::create_dir_all(&folder).map_err(|error| format!("cannot create {DIRECTORY} folder: {error}"))?;
    let notice = format!(
        "Voxelight Launcher ships this unofficial Windows x64 build of LWJGL {} (lwjgl.dll).\r\n\
         It prevents a startup crash when a thread ends before LWJGL has initialized.\r\n\
         Please report problems with this build to Voxelight Launcher.\r\n\
         SHA-256 {}\r\n\
         Source, patch and build instructions at {}\r\n",
        build.version,
        build.patched_sha256,
        source_url()
    );
    ensure_file(
        &folder,
        "NOTICE.txt",
        notice.as_bytes(),
        &sha256_bytes(notice.as_bytes()),
    )?;
    for &(name, text) in LICENSES {
        ensure_file(&folder, name, text, &sha256_bytes(text))?;
    }
    // The last disk check before the caller hands the absolute path to Java.
    ensure_file(&folder, "lwjgl.dll", build.bytes, build.patched_sha256)
}

#[cfg(test)]
mod tests;
