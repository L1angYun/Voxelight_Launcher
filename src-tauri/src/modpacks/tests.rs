use crate::{
    archives::{MAX_METADATA, MAX_ZIP_ENTRIES, archive_relative, extract_zip_layer, inspect_zip, inspect_zip_reader, suspicious_ratio},
    curseforge_pack::{CurseManifest, resolve_manifest},
    curseforge_packs::cf_platform,
    errors::modpacks::{MANIFEST_FILE_MISSING, MANIFEST_PROJECT_MISSING, MANUAL_DOWNLOAD, NOT_RELEASE},
    instance_dependencies::instance_dependencies,
    launcher_pack::{McbbsAddon, McbbsManifest, mcbbs_dependencies},
    modpacks::*,
    pack_cleanup::{SWEEP_THREADS, cleanup_stale_pack_staging, cleanup_stale_pack_staging_at_startup},
    pack_export::{SharedExportOptions, build_shared_export_plan, check_export_size, export_confirmed_shared_pack},
    pack_files::{MAX_PACK_FILE_TRIES, PackFileDownload, fetch_part, fetch_whole, stage_copy, staged_receipt, sweep_pack_cache_directory},
    pack_staging::{KEPT_STAGE_MARKER, KEPT_STAGE_PREFIX, PACK_STAGING_DIRECTORY},
    pack_versions::curseforge_pack_versions,
    parts::range_server::{RangeServer, Scripted},
    staged_pack::PackIndex, test_points::hook,
};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::io::{Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn zip_in_memory(build: impl FnOnce(&mut ZipWriter<std::io::Cursor<Vec<u8>>>)) -> ZipArchive<std::io::Cursor<Vec<u8>>> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    build(&mut zip);
    let bytes = zip.finish().unwrap().into_inner();
    ZipArchive::new(std::io::Cursor::new(bytes)).unwrap()
}

fn write_zip_entries(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// Rewrites an entry's declared uncompressed size in both headers, leaving
/// the archive tiny on disk. The import inspections read these declared
/// sizes, so a >8 GiB expansion can be tested without writing it.
fn declare_uncompressed_size(path: &Path, name: &str, declared: u32) {
    let mut bytes = fs::read(path).unwrap();
    let mut at = 0usize;
    let mut patched = false;
    while let Some(found) = bytes[at..].windows(4).position(|window| window == b"PK\x01\x02") {
        let central = at + found;
        let name_len = u16::from_le_bytes([bytes[central + 28], bytes[central + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[central + 30], bytes[central + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[central + 32], bytes[central + 33]]) as usize;
        let entry_name = &bytes[central + 46..central + 46 + name_len];
        if entry_name == name.as_bytes() {
            bytes[central + 24..central + 28].copy_from_slice(&declared.to_le_bytes());
            let local = u32::from_le_bytes([
                bytes[central + 42],
                bytes[central + 43],
                bytes[central + 44],
                bytes[central + 45],
            ]) as usize;
            if bytes.get(local..local + 4) == Some(b"PK\x03\x04") {
                bytes[local + 22..local + 26].copy_from_slice(&declared.to_le_bytes());
            }
            patched = true;
        }
        at = central + 46 + name_len + extra_len + comment_len;
    }
    assert!(patched, "entry {name} not found");
    fs::write(path, bytes).unwrap();
}

#[test]
fn c6_zip_entry_cap_is_inclusive_at_the_limit() {
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let archive = |count: usize| {
        zip_in_memory(|zip| {
            for n in 0..count {
                zip.start_file(format!("f{n}"), stored).unwrap();
            }
        })
    };
    let mut at_limit = archive(MAX_ZIP_ENTRIES);
    assert_eq!(inspect_zip_reader(&mut at_limit, u64::MAX, u64::MAX, None), Ok(()));
    let mut over = archive(MAX_ZIP_ENTRIES + 1);
    assert_eq!(
        inspect_zip_reader(&mut over, u64::MAX, u64::MAX, None),
        Err("ZIP 文件数量超过限制".into())
    );
}

fn forged_zip64(entries: u64, directory_size: u64, directory_offset: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"PK\x06\x06");
    bytes.extend_from_slice(&44u64.to_le_bytes());
    bytes.extend_from_slice(&45u16.to_le_bytes());
    bytes.extend_from_slice(&45u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&entries.to_le_bytes());
    bytes.extend_from_slice(&entries.to_le_bytes());
    bytes.extend_from_slice(&directory_size.to_le_bytes());
    bytes.extend_from_slice(&directory_offset.to_le_bytes());
    bytes.extend_from_slice(b"PK\x06\x07");
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(b"PK\x05\x06");
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
    bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
    bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

#[test]
fn forged_zip_end_records_are_refused_before_opening() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/pack-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let huge_entries = root.join("huge-entries.zip");
    fs::write(&huge_entries, forged_zip64(1_000_000, 0, 0)).unwrap();
    assert_eq!(
        inspect_zip_limits_controlled(
            &huge_entries,
            MAX_ZIP_BYTES,
            MAX_ZIP_BYTES,
            MAX_ZIP_BYTES,
            None,
        )
        .unwrap_err(),
        "ZIP 文件数量超过限制"
    );
    let directory_past_end = root.join("directory-past-end.zip");
    fs::write(&directory_past_end, forged_zip64(0, 1_000_000, 0)).unwrap();
    assert_eq!(
        inspect_zip_limits_controlled(
            &directory_past_end,
            MAX_ZIP_BYTES,
            MAX_ZIP_BYTES,
            MAX_ZIP_BYTES,
            None,
        )
        .unwrap_err(),
        "文件不是有效 ZIP 压缩包"
    );
    fs::remove_dir_all(root).unwrap();
}

fn classic_zip_with_exact_entry_count(count: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for index in 0..count {
        let name = format!("f{index:05}");
        let offset = bytes.len() as u32;
        bytes.extend_from_slice(b"PK\x03\x04");
        bytes.extend_from_slice(&20u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let directory_offset = bytes.len() as u32;
    let directory_size = central.len() as u32;
    bytes.extend_from_slice(&central);
    bytes.extend_from_slice(b"PK\x05\x06");
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&(count as u16).to_le_bytes());
    bytes.extend_from_slice(&(count as u16).to_le_bytes());
    bytes.extend_from_slice(&directory_size.to_le_bytes());
    bytes.extend_from_slice(&directory_offset.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

fn stored_zip64_archive(prefix: &[u8], comment: &[u8], trailing: &[u8]) -> Vec<u8> {
    let name = b"entry.txt";
    let data = b"hello";
    let mut image = Vec::new();
    image.extend_from_slice(b"PK\x03\x04");
    image.extend_from_slice(&20u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&(data.len() as u32).to_le_bytes());
    image.extend_from_slice(&(data.len() as u32).to_le_bytes());
    image.extend_from_slice(&(name.len() as u16).to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(name);
    image.extend_from_slice(data);

    let directory_offset = image.len() as u64;
    image.extend_from_slice(b"PK\x01\x02");
    image.extend_from_slice(&20u16.to_le_bytes());
    image.extend_from_slice(&20u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&(data.len() as u32).to_le_bytes());
    image.extend_from_slice(&(data.len() as u32).to_le_bytes());
    image.extend_from_slice(&(name.len() as u16).to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(name);
    let directory_size = image.len() as u64 - directory_offset;
    let record_offset = image.len() as u64;

    image.extend_from_slice(b"PK\x06\x06");
    image.extend_from_slice(&44u64.to_le_bytes());
    image.extend_from_slice(&45u16.to_le_bytes());
    image.extend_from_slice(&45u16.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&1u64.to_le_bytes());
    image.extend_from_slice(&1u64.to_le_bytes());
    image.extend_from_slice(&directory_size.to_le_bytes());
    image.extend_from_slice(&directory_offset.to_le_bytes());
    image.extend_from_slice(b"PK\x06\x07");
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&record_offset.to_le_bytes());
    image.extend_from_slice(&1u32.to_le_bytes());

    image.extend_from_slice(b"PK\x05\x06");
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&1u16.to_le_bytes());
    image.extend_from_slice(&1u16.to_le_bytes());
    image.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    image.extend_from_slice(&(directory_offset as u32).to_le_bytes());
    image.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    image.extend(comment);

    let mut bytes = prefix.to_vec();
    bytes.extend(image);
    bytes.extend(trailing);
    bytes
}

#[test]
fn classic_zip_with_65535_entries_passes_preflight() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/pack-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let path = root.join("classic-65535.zip");
    fs::write(&path, classic_zip_with_exact_entry_count(65_535)).unwrap();
    let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(reader.len(), 65_535);
    assert!(
        open_zip_checked(&path).is_ok(),
        "preflight refused a classic 65,535-entry archive accepted by ZipArchive::new"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn prefixed_zip64_archive_passes_preflight() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/pack-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let path = root.join("prefixed-zip64.zip");
    let mut prefix = vec![0x90u8; 4096];
    prefix[..2].copy_from_slice(b"MZ");
    fs::write(&path, stored_zip64_archive(&prefix, b"", b"")).unwrap();
    let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(reader.len(), 1);
    assert!(
        open_zip_checked(&path).is_ok(),
        "preflight refused a prefixed ZIP64 archive accepted by ZipArchive::new"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn prefixed_zip64_archive_ignores_an_earlier_decoy_end_record() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/pack-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let path = root.join("prefixed-zip64-decoy.zip");
    let mut prefix = vec![0x90u8; 4096];
    prefix[..2].copy_from_slice(b"MZ");
    let mut bytes = stored_zip64_archive(&prefix, b"", b"");
    // The locator's record offset is relative to the ZIP image. Put a decoy
    // ZIP64 end record earlier in the self-extracting prefix; the reader
    // rejects it as inconsistent and keeps searching for the real record.
    let locator = bytes.len() - 22 - 20;
    let decoy = 512usize;
    let record_size = (locator - decoy - 12) as u64;
    bytes[decoy..decoy + 4].copy_from_slice(b"PK\x06\x06");
    bytes[decoy + 4..decoy + 12].copy_from_slice(&record_size.to_le_bytes());
    bytes[decoy + 12..decoy + 14].copy_from_slice(&45u16.to_le_bytes());
    bytes[decoy + 14..decoy + 16].copy_from_slice(&45u16.to_le_bytes());
    bytes[decoy + 16..decoy + 20].copy_from_slice(&0u32.to_le_bytes());
    bytes[decoy + 20..decoy + 24].copy_from_slice(&0u32.to_le_bytes());
    bytes[decoy + 24..decoy + 32].copy_from_slice(&1_000_000u64.to_le_bytes());
    bytes[decoy + 32..decoy + 40].copy_from_slice(&1_000_000u64.to_le_bytes());
    bytes[decoy + 40..decoy + 48].copy_from_slice(&0u64.to_le_bytes());
    bytes[decoy + 48..decoy + 56].copy_from_slice(&0u64.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(reader.len(), 1);
    assert!(
        open_zip_checked(&path).is_ok(),
        "preflight refused a prefixed ZIP64 archive accepted by ZipArchive::new"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn zip64_archive_with_long_comment_passes_preflight() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/pack-tests")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&root).unwrap();
    let path = root.join("long-comment-zip64.zip");
    let comment = vec![b'c'; 65_535];
    fs::write(&path, stored_zip64_archive(&[], &comment, &[0u8; 8])).unwrap();
    let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(reader.len(), 1);
    assert_eq!(reader.comment().len(), comment.len());
    assert!(
        open_zip_checked(&path).is_ok(),
        "preflight refused a ZIP64 archive with a maximum-length comment accepted by ZipArchive::new"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn c6_compression_ratio_boundaries() {
    const MIB: u64 = 1024 * 1024;
    assert!(!suspicious_ratio(MIB, 1), "1 MiB itself is never checked");
    assert!(!suspicious_ratio(MIB + 1000, (MIB + 1000) / 1000), "exactly 1000:1 is allowed");
    assert!(suspicious_ratio(1001 * 2 * MIB, 2 * MIB), "1001:1 is refused");
    assert!(!suspicious_ratio(16 * MIB, 0), "a zero compressed size is not a ratio");

    let zeros = vec![0u8; 16 * MIB as usize];
    let entry = |method| {
        zip_in_memory(|zip| {
            zip.start_file("zeros.bin", SimpleFileOptions::default().compression_method(method))
                .unwrap();
            std::io::Write::write_all(zip, &zeros).unwrap();
        })
    };
    let mut deflated = entry(CompressionMethod::Deflated);
    {
        let file = deflated.by_index(0).unwrap();
        assert!(
            file.size() / file.compressed_size() > 1000,
            "fixture precondition: deflated zeros exceed 1000:1"
        );
    }
    assert_eq!(
        inspect_zip_reader(&mut deflated, u64::MAX, u64::MAX, None),
        Err("ZIP 压缩比例异常，拒绝解压".into())
    );
    let mut stored = entry(CompressionMethod::Stored);
    assert_eq!(inspect_zip_reader(&mut stored, u64::MAX, u64::MAX, None), Ok(()));
}

#[test]
fn c6_import_requires_a_modrinth_index_for_online_installs_and_checks_cancel_before_publish() {
    let source = crate::storage::executable_source(include_str!("../modpacks.rs"));
    let (_, body) = source.split_once("async fn import_inner(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let origin = body.find("if origin.as_ref().is_some_and(|origin| !origin.matches_archive(modrinth, curse)) {").unwrap();
    let stage = body.find("pack_staging_directory(&root)?").unwrap();
    assert!(origin < stage, "a non-Modrinth archive with a Modrinth origin stops before staging");
    let lock = body.find("write_import_lock(").unwrap();
    let publish = body.find("publish_stage(&mut owned_stage, &final_dir)").unwrap();
    let checkpoint = body[lock..publish].rfind("state.control.checkpoint().await?;").map(|at| lock + at);
    assert!(checkpoint.is_some_and(|at| at > lock), "cancellation is checked after the lock and before publishing");
}

const IMPORT_FABRIC: &str = "fabric-loader-0.16.9-1.21.1";

/// An empty game folder under `root` and its launcher state.
pub(crate) fn import_fixture(root: &Path) -> Arc<LauncherState> {
    let game = root.join("game");
    fs::create_dir_all(&game).unwrap();
    let mut config = crate::models::Config {
        game_directory: game.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    Arc::new(LauncherState::test_fixture(
        root.join("data"),
        crate::models::Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ))
}

/// What the Fabric 1.21.1 install writes into `game`: the vanilla base and
/// the loader folder, each only if it is not there yet.
fn import_fabric_install(
    game: PathBuf,
) -> impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> {
    move |deps| {
        assert_eq!(deps.get("minecraft").map(String::as_str), Some("1.21.1"));
        assert_eq!(deps.get("fabric-loader").map(String::as_str), Some("0.16.9"));
        for (id, metadata) in [
            ("1.21.1", json!({ "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main" })),
            (IMPORT_FABRIC, json!({
                "id": IMPORT_FABRIC, "inheritsFrom": "1.21.1",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
                "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
            })),
        ] {
            let directory = game.join("versions").join(id);
            if !directory.exists() {
                fs::create_dir_all(&directory).unwrap();
                fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
            }
        }
        Ok((IMPORT_FABRIC.into(), "fabric".into(), "0.16.9".into()))
    }
}

/// The names of the regular files directly in `directory`, sorted.
fn top_level_files(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

const PACK_ICON_PNG: &[u8] = include_bytes!("../../icons/32x32.png");

#[test]
fn modrinth_project_icon_is_optional_and_uses_the_download_allowlist() {
    let root = test_root();
    let state = import_fixture(&root);
    let mut metadata = json!({"id": "fixture", "title": "Fixture", "project_type": "modpack"});
    let parse_icon = |metadata: &Value| {
        let project: ApiProject = serde_json::from_value(metadata.clone()).unwrap();
        project_icon_request(&state, project.icon_url.as_str()).map(|request| request.build().unwrap().url().to_string())
    };
    assert_eq!(parse_icon(&metadata), None);
    metadata["icon_url"] = json!("https://cdn.modrinth.com/data/fixture/icon.png");
    assert_eq!(parse_icon(&metadata).as_deref(), metadata["icon_url"].as_str());
    metadata["icon_url"] = json!("https://cdn.modrinth.com.example.test/icon.png");
    assert_eq!(parse_icon(&metadata), None);
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_import_accepts_no_override_layer_and_ignores_unselected_files() {
    let root = test_root();
    let state = import_fixture(&root);
    c12_save_key(&state);
    let archive = root.join("pack.zip");
    let stage = root.join("stage");
    fs::create_dir(&stage).unwrap();
    let mut manifest = json!({
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Fixture",
        "minecraft": {"version": "1.21.1", "modLoaders": []}, "files": []
    });
    for _ in 0..2 {
        write_zip_entries(&archive, &[
            ("manifest.json", manifest.to_string().as_bytes()),
            ("overrides/ignored.txt", b"no layer"),
        ]);
        let pack = block_on(curse_into(&state, &archive, &stage, None, false)).unwrap();
        assert!(pack.override_paths.is_empty());
        assert!(top_level_files(&stage).is_empty());
        manifest["overrides"] = json!("");
    }
    manifest["overrides"] = json!("../invalid");
    manifest["files"] = json!([{"projectID": 1, "fileID": 1, "required": true}]);
    write_zip_entries(&archive, &[("manifest.json", manifest.to_string().as_bytes())]);
    let api = RangeServer::new(vec![c12_json(json!({"data": []}))]);
    let _endpoints = c12_endpoints(&state, &api);
    let error = block_on(curse_into(&state, &archive, &stage, None, false)).err().unwrap();
    assert_eq!(error, archive_relative("../invalid").unwrap_err());
    assert_eq!(api.count(), 0, "an unsafe prefix stops before manifest resolution");
    drop(state);
    cleanup(&root);
}

#[test]
fn c26_registered_online_pack_is_complete_before_the_icon_and_after_restart() {
    use crate::downloads::{DownloadControl, RetryRequest};
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path();
    let mut state = import_fixture(root);
    let data_dir = state.data_dir.clone();
    Arc::get_mut(&mut state).unwrap().control = DownloadControl::load(data_dir.clone(), 0, &Default::default()).unwrap();
    let archive = root.join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
        "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
    });
    write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
    let task = state.control.begin_recorded("modpack", "pack", "Pack", None, RetryRequest::ModrinthModpack {
        project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
    }).unwrap();
    let origin = PackOrigin::Modrinth {
        project_id: "pack".into(), version_id: "v1".into(), version_number: "1".into(),
    };
    set_import_install(import_fabric_install(root.join("game")));
    let pack = block_on(import_inner(None, &state, &archive, None, None, false, Some(origin))).unwrap();
    let before_icon = state.control.list().remove(0);
    let registered = state.snapshot().unwrap();
    drop(state);

    // Simulate losing the terminal journal write just after registration.
    let journal = data_dir.join("download-jobs.json");
    let mut jobs: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    jobs[0]["status"] = json!("running");
    jobs[0]["resultInstanceId"] = Value::Null;
    jobs[0]["resultGameFolder"] = Value::Null;
    fs::write(&journal, jobs.to_string()).unwrap();
    let reopened = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
    let row = reopened.list().remove(0);
    assert_eq!(row.status, "completed");
    assert!(!row.retryable && reopened.queue_retry(&task).is_err());
    assert_eq!(row.result_instance_id.as_ref(), Some(&pack.instance.id));
    assert_eq!(row.result_game_folder.as_ref(), Some(&pack.instance.game_folder));
    assert_eq!(before_icon.status, "completed");
    assert_eq!(registered.instances.len(), 1);
    let mut published = registered.clone();
    published.instances[0].hidden = true;
    fs::write(&journal, jobs.to_string()).unwrap();
    let stale = DownloadControl::load(data_dir.clone(), 0, &published).unwrap();
    assert!(!stale.list()[0].retryable && stale.list()[0].result_instance_id.is_none());
    published.instances.clear();
    fs::write(&journal, jobs.to_string()).unwrap();
    let unregistered = DownloadControl::load(data_dir.clone(), 0, &published).unwrap();
    assert!(!unregistered.list()[0].retryable);

    let game = root.join("game");
    let offline = root.join("offline");
    fs::rename(&game, &offline).unwrap();
    fs::write(&journal, jobs.to_string()).unwrap();
    let disconnected = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
    disconnected.set_retry_folder(&registered.config.game_directory);
    let offered = disconnected.list()[0].retryable;
    fs::rename(&offline, &game).unwrap();
    assert!(disconnected.queue_retry(&task).is_err(), "the original install is back");
    assert!(!offered && disconnected.list().len() == 1);
    disconnected.refresh_deferred_packs(&registered);
    assert_eq!(disconnected.list()[0].status, "completed");

    let lock = Path::new(&pack.instance.game_directory).join(".launcher-pack.json");
    let bytes = fs::read(&lock).unwrap();
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    fs::write(&journal, jobs.to_string()).unwrap();
    let unreadable = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
    unreadable.set_retry_folder(&registered.config.game_directory);
    assert!(!unreadable.list()[0].retryable && unreadable.queue_retry(&task).is_err());
    fs::remove_dir(&lock).unwrap();
    fs::write(&lock, &bytes).unwrap();
    assert!(unreadable.queue_retry(&task).is_err());

    // A different installation at the same path is not this task.
    fs::write(Path::new(&pack.instance.game_directory).join(".launcher-pack.json"), b"{}").unwrap();
    fs::write(&journal, jobs.to_string()).unwrap();
    let missing = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
    missing.set_retry_folder(&registered.config.game_directory);
    assert!(missing.list()[0].retryable);
    fs::write(&lock, bytes).unwrap();
    assert!(missing.queue_retry(&task).is_err(), "revalidate on admission");
    assert!(!missing.list()[0].retryable, "hide Retry once the original installation returns");
    fs::rename(&pack.instance.game_directory, root.join("removed")).unwrap();
    assert!(missing.queue_retry(&task).is_ok(), "confirmed absent installation");
}

#[test]
fn pack_import_clips_titles_and_removes_controls() {
    let root = test_root();
    let state = import_fixture(&root);
    let archive = root.join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": format!("A\t{}", "b".repeat(90)),
        "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
    });
    write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
    for (name, expected) in [(None, format!("A{}", "b".repeat(79))), (Some("My\nPack".into()), "MyPack".into())] {
        set_import_install(import_fabric_install(root.join("game")));
        let imported = block_on(import_inner(None, &state, &archive, name, None, false, None)).unwrap();
        assert_eq!(imported.instance.name, expected);
    }
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_import_rejects_an_unreadable_lock_before_installing_dependencies() {
    let root = test_root();
    let state = import_fixture(&root);
    let archive = root.join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
        "files": [], "dependencies": {"minecraft": "1.21.1"}
    });
    write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
    let origin = PackOrigin::Modrinth {
        project_id: "pack".into(), version_id: "ver".into(), version_number: "a".repeat(257),
    };
    let error = block_on(import_inner(None, &state, &archive, None, None, false, Some(origin))).err().unwrap();
    assert_eq!(error, crate::errors::modpacks::LOCK_INVALID);
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_import_rejects_an_oversized_lock_without_writing_it() {
    let root = test_root();
    let state = import_fixture(&root);
    let archive = root.join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
        "files": [], "dependencies": {"minecraft": "1.21.1"}
    });
    write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
    let staged = block_on(mrpack_into(&state, &archive, &root, false)).unwrap();
    let prefix = format!("{}/", "a".repeat(127)).repeat(64);
    let records: Vec<_> = (0..2048).map(|i| FileRecord {
        relative: format!("{prefix}{i}"), size: 1, sha256: "a".repeat(64),
    }).collect();
    let origin = PackOrigin::Modrinth {
        project_id: "pack".into(), version_id: "ver".into(), version_number: "1".into(),
    };
    let result = write_import_lock(&root, &staged, Some(&origin), &records, false);
    assert_eq!(result.err().as_deref(), Some(crate::errors::modpacks::LOCK_INVALID));
    assert!(!root.join(".launcher-pack.json").exists());
    drop(state);
    cleanup(&root);
}

#[test]
fn local_pack_imports_use_only_a_valid_icon_at_the_overrides_root() {
    let root = test_root();
    let state = import_fixture(&root);
    c12_save_key(&state);
    for (extension, name, embedded_icon) in [
        ("mrpack", "Modrinth local", Some(PACK_ICON_PNG)),
        ("zip", "CurseForge local", Some(PACK_ICON_PNG)),
        ("zip", "Broken icon", Some(b"not an image")),
        ("mrpack", "Nested icon", None),
    ] {
        let archive = root.join(format!("{name}.{extension}"));
        let mut overrides = vec![("config/icon.png", PACK_ICON_PNG)];
        if let Some(icon) = embedded_icon {
            overrides.push(("icon.png", icon));
        }
        if extension == "zip" {
            c12_zip(&archive, name, Vec::new(), &overrides);
        } else {
            let index = json!({
                "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": name,
                "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
            }).to_string();
            let entries: Vec<_> = overrides.iter().map(|(path, bytes)| (format!("overrides/{path}"), *bytes)).collect();
            let mut files = vec![("modrinth.index.json", index.as_bytes())];
            files.extend(entries.iter().map(|(path, bytes)| (path.as_str(), *bytes)));
            write_zip_entries(&archive, &files);
        }
        set_import_install(import_fabric_install(root.join("game")));
        let imported = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
        let path = imported.instance.icon_path.as_deref().map(Path::new);
        if embedded_icon == Some(PACK_ICON_PNG) {
            let icon = root.join("game/versions").join(name).join("icon.png");
            assert_eq!(path, Some(icon.as_path()));
            assert_eq!(fs::read(&icon).unwrap(), PACK_ICON_PNG);
            let record = crate::instance_guards::instance(&state.snapshot().unwrap(), &imported.instance.id).unwrap();
            assert_eq!(record.icon_path, imported.instance.icon_path);
        } else {
            assert_eq!(path, None);
        }
    }
    drop(state);
    cleanup(&root);
}

#[test]
fn project_icon_responses_enforce_status_content_and_length_without_failing_install() {
    use base64::{engine::general_purpose::STANDARD, Engine};

    let root = test_root();
    let state = import_fixture(&root);
    let oversized = vec![0; 512 * 1024 + 1];
    let no_image_data = [&PACK_ICON_PNG[..33], &PACK_ICON_PNG[PACK_ICON_PNG.len() - 12..]].concat();
    let jpeg = STANDARD.decode(concat!(
        "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0",
        "NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/9oACAEBAAA/AOPr/9k=",
    )).unwrap();
    let webp = STANDARD.decode("UklGRjQAAABXRUJQVlA4ICgAAACQAQCdASoBAAEAAUAmJaACdLoAA5gA/vvBK67xaUa/+Wf+f3xd4cAA").unwrap();
    let valid_formats = [
        ("icon.png", PACK_ICON_PNG),
        ("icon.jpg", jpeg.as_slice()),
        ("icon.webp", webp.as_slice()),
        (".voxelight-icon/icon.png", PACK_ICON_PNG),
    ];
    let mut responses = vec![
        Scripted::status(404).with_body(PACK_ICON_PNG.to_vec()),
        Scripted::ok(b"<svg xmlns='http://www.w3.org/2000/svg'/>", "fixture"),
        Scripted::ok(&no_image_data, "fixture"),
        Scripted::ok(&oversized, "fixture"),
        Scripted::ok(&oversized, "fixture").without_length(),
    ];
    responses.extend(valid_formats.iter().map(|(_, bytes)| {
        Scripted::ok(bytes, "fixture").with_headers(vec![("Content-Type", "application/octet-stream".into())])
    }));
    let server = RangeServer::new(responses);
    let dir = root.join("game/versions/Installed pack");
    fs::create_dir_all(&dir).unwrap();
    let config = state.snapshot().unwrap().config;
    let instance = crate::instance_scan::build_version_instance(
        "Installed pack", "Installed pack", &dir, &config.game_directory, "fabric", "0.16.9",
    ).unwrap();
    fs::write(dir.join(crate::pack_lock::LOCK), b"Aurora").unwrap();
    let mut result = PackImportResult {
        icon_url: None,
        lock_sha256: Some(crate::storage::sha256_bytes(b"Aurora")),
        instance: crate::instance_scan::register_version_instance(&state, instance).unwrap(),
        downloaded: 0,
        skipped_optional: 0,
        warnings: Vec::new(),
    };
    let network = client(&state, true).unwrap();
    let request = || network.get(local(&server));
    block_on(async {
        for _ in 0..5 {
            keep_project_icon(&state, &mut result, Some(request())).await;
            assert!(result.instance.icon_path.is_none());
            assert_eq!(top_level_files(&dir), [crate::pack_lock::LOCK]);
        }
        for (file_name, bytes) in valid_formats {
            keep_project_icon(&state, &mut result, Some(request())).await;
            let expected = dir.join(file_name);
            assert_eq!(result.instance.icon_path.as_deref().map(Path::new), Some(expected.as_path()));
            assert_eq!(fs::read(expected).unwrap(), bytes);
        }
    });
    assert_eq!(fs::read(dir.join("icon.png")).unwrap(), PACK_ICON_PNG);
    assert_eq!(server.count(), 9);
    let record = crate::instance_guards::instance(&state.snapshot().unwrap(), &result.instance.id).unwrap();
    assert_eq!(record.icon_path, result.instance.icon_path);
    drop(state);
    cleanup(&root);
}

fn visible_versions(state: &LauncherState) -> Vec<String> {
    crate::instance_scan::sync_version_instances(state).unwrap();
    let mut versions: Vec<String> = crate::instance_records::visible_instances(&state.snapshot().unwrap())
        .into_iter()
        .map(|instance| instance.version_id)
        .collect();
    versions.sort();
    versions
}

#[test]
fn personal_backup_named_manifest_restores_worlds_and_profile() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let source = import_fixture(&root.path().join("source"));
    let archive = root.path().join("manifest.zip");
    let game = PathBuf::from(source.snapshot().unwrap().config.game_directory);
    let pack = game.join("versions/manifest");
    fs::create_dir_all(pack.join("saves/Example")).unwrap();
    fs::write(pack.join("saves/Example/level.dat"), b"level").unwrap();
    fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
    fs::write(game.join("versions/1.21.1/1.21.1.json"), br#"{"id":"1.21.1","type":"release"}"#).unwrap();
    fs::write(pack.join("manifest.json"), br#"{"id":"manifest","inheritsFrom":"1.21.1",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}"#).unwrap();
    fs::write(pack.join(".launcher-pack.json"),
        br#"{"dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#).unwrap();
    let record = crate::instance_scan::build_version_instance(
        "manifest", "manifest", &pack, game.to_str().unwrap(), "fabric", "0.16.9",
    ).unwrap();
    let record = crate::instance_scan::register_version_instance(&source, record).unwrap();
    let output = archive.clone();
    block_on(async move {
        tokio::task::spawn_blocking(move || {
            crate::instance_export::export_zip_inner(&source, &record.id, output.to_str().unwrap())
        }).await.unwrap().unwrap();
    });

    let target = import_fixture(&root.path().join("target"));
    set_import_install(import_fabric_install(root.path().join("target/game")));
    let result = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
    let restored = Path::new(&result.instance.game_directory);
    assert_eq!(fs::read(restored.join("saves/Example/level.dat")).unwrap(), b"level");
    assert!(crate::instance_records::profile_is_owned(&target.snapshot().unwrap(), &restored.join("manifest.json")));
}

#[test]
fn aurora_personal_import_keeps_undo_recoverable_with_parked_mods() {
    use crate::file_inventory::collect_files;
    use crate::resource_history::{Journal, history_root, journal_path, save_journal};
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let source = import_fixture(&root.path().join("source"));
    let game = root.path().join("source/game");
    import_fabric_install(game.clone())(&BTreeMap::from([
        ("minecraft".into(), "1.21.1".into()), ("fabric-loader".into(), "0.16.9".into()),
    ])).unwrap();
    crate::instance_profiles::write_instance_profile(&source, &game, "Aurora", "1.21.1", IMPORT_FABRIC, "fabric").unwrap();
    let pack = game.join("versions/Aurora");
    let record = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", &pack, game.to_str().unwrap(), "fabric", "0.16.9",
    ).unwrap();
    let record = crate::instance_scan::register_version_instance(&source, record).unwrap();
    let mods = pack.join("mods");
    let id = uuid::Uuid::new_v4().to_string();
    let path = journal_path(&history_root(&mods).unwrap(), &id).unwrap();
    let before = path.parent().unwrap().join("before");
    let forward = path.parent().unwrap().join("rolled-forward");
    fs::create_dir_all(&before).unwrap();
    fs::write(before.join("Aurora.jar"), b"original").unwrap();
    fs::write(mods.join("Aurora.jar"), b"updated").unwrap();
    fs::rename(&mods, &forward).unwrap();
    save_journal(&path, &Journal {
        id: id.clone(), name: "Aurora".into(), status: "rollingBack".into(),
        created_at: chrono::Utc::now().to_rfc3339(), directory: mods.display().to_string(),
        projects: vec!["Aurora".into()], before_exists: true, returning_inventory: None,
        before: collect_files(&before).unwrap(), after: collect_files(&forward).unwrap(),
    }).unwrap();
    let archive = root.path().join("Aurora.zip");
    let output = archive.clone();
    block_on(async move {
        tokio::task::spawn_blocking(move || {
            crate::instance_export::export_zip_inner(&source, &record.id, output.to_str().unwrap())
        }).await.unwrap().unwrap();
    });
    let target = import_fixture(&root.path().join("target"));
    set_import_install(import_fabric_install(root.path().join("target/game")));
    let imported = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap().instance;
    let restored = Path::new(&imported.game_directory);
    assert!(restored.join("saves").is_dir());
    let live = restored.join("mods");
    assert!(crate::resource_transactions::history(&live).unwrap()[0].can_recover);
    assert!(!live.exists(), "import filled the vacancy needed by Undo");
    assert_eq!(crate::resource_transactions::recover_one(&live, &id).unwrap().status, "rolledBack");
    assert_eq!(fs::read(live.join("Aurora.jar")).unwrap(), b"original");
    crate::resource_transactions::require_no_resource_transaction(restored).unwrap();
}

#[test]
fn imported_pack_is_isolated_without_a_registration() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(root.path());
    let game = root.path().join("game");
    fs::create_dir_all(game.join("saves")).unwrap();
    let archive = root.path().join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
        "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
    });
    write_zip_entries(&archive, &[
        ("modrinth.index.json", index.to_string().as_bytes()),
        ("overrides/servers.dat", b"servers"),
    ]);
    set_import_install(import_fabric_install(game.clone()));
    block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
    let own = game.join("versions/Pack");
    assert_eq!(crate::instance_scan::decide_version_isolation(&game, "Pack", false).unwrap(), (true, own.clone()));
    assert!(own.join("mods").is_dir() && own.join("saves").is_dir());
}

#[test]
fn a_personal_backup_of_a_version_folder_imports_into_a_free_and_a_taken_name() {
    let root = test_root();
    // The instance on the old PC: a named Fabric instance with its mods and
    // worlds, and a client jar and profile backup left in its folder.
    let source = import_fixture(&root.join("source"));
    let source_game = root.join("source/game");
    import_fabric_install(source_game.clone())(&BTreeMap::from([
        ("minecraft".to_owned(), "1.21.1".to_owned()),
        ("fabric-loader".to_owned(), "0.16.9".to_owned()),
    ]))
    .unwrap();
    crate::instance_profiles::write_instance_profile(&source, &source_game, "Pack", "1.21.1", IMPORT_FABRIC, "fabric")
        .unwrap();
    let pack = source_game.join("versions/Pack");
    fs::create_dir_all(pack.join("mods")).unwrap();
    fs::write(pack.join("mods/sodium.jar"), b"mod bytes").unwrap();
    fs::create_dir_all(pack.join("saves/World")).unwrap();
    fs::write(pack.join("saves/World/level.dat"), b"world bytes").unwrap();
    fs::write(pack.join("Pack.jar"), b"old client copy").unwrap();
    fs::write(pack.join(format!("Pack.json.backup-{}", uuid::Uuid::new_v4())), b"{}").unwrap();
    fs::write(pack.join("Pack.json.backup-manual"), b"manual").unwrap();
    let icon_relative = Path::new(PACK_ICON_SUBDIRECTORY).join("icon.png");
    let old_icon = pack.join(&icon_relative);
    fs::create_dir_all(old_icon.parent().unwrap()).unwrap();
    fs::write(&old_icon, PACK_ICON_PNG).unwrap();
    let game_folder = source.snapshot().unwrap().config.game_directory;
    let mut record = crate::instance_scan::build_version_instance("Pack", "Pack", &pack, &game_folder, "fabric", "0.16.9").unwrap();
    record.icon_path = Some(old_icon.to_string_lossy().into_owned());
    let record = crate::instance_scan::register_version_instance(&source, record).unwrap();
    let archive = root.join("Pack backup.zip");
    let (exporter, output) = (source.clone(), archive.to_string_lossy().into_owned());
    block_on(async move {
        tokio::task::spawn_blocking(move || crate::instance_export::export_zip_inner(&exporter, &record.id, &output)).await
    })
    .unwrap()
    .unwrap();

    // A new PC: an empty game folder, where the original name is free.
    let target = import_fixture(&root.join("target"));
    let target_game = root.join("target/game");
    set_import_install(import_fabric_install(target_game.clone()));
    let first = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
    assert_eq!(first.instance.version_id, "Pack");
    let folder = target_game.join("versions/Pack");
    assert_eq!(top_level_files(&folder), ["Pack.json", "Pack.json.backup-manual"]);
    let restored_icon = folder.join(&icon_relative);
    assert_eq!(first.instance.icon_path.as_deref().map(Path::new), Some(restored_icon.as_path()));
    assert_eq!(fs::read(restored_icon).unwrap(), PACK_ICON_PNG);
    let profile: Value = serde_json::from_slice(&fs::read(folder.join("Pack.json")).unwrap()).unwrap();
    assert_eq!((profile["id"].as_str(), profile["inheritsFrom"].as_str()), (Some("Pack"), Some("1.21.1")));
    assert!(crate::instance_records::profile_is_owned(&target.snapshot().unwrap(), &folder.join("Pack.json")));
    assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"mod bytes");
    assert_eq!(fs::read(folder.join("saves/World/level.dat")).unwrap(), b"world bytes");
    // The loader folder this import installed is hidden behind it.
    assert_eq!(first.instance.derived_from.as_deref(), Some(IMPORT_FABRIC));
    assert_eq!(visible_versions(&target), ["1.21.1", "Pack"]);

    // The same backup again: the name is taken, so it gets its own folder
    // without the old profile beside the new one.
    set_import_install(import_fabric_install(target_game.clone()));
    let second = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
    assert_eq!(second.instance.version_id, "Pack-2");
    let folder = target_game.join("versions/Pack-2");
    assert_eq!(top_level_files(&folder), ["Pack-2.json", "Pack.json.backup-manual"]);
    assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"mod bytes");
    assert_eq!(second.instance.derived_from, None, "the loader folder was already there");
    assert_eq!(visible_versions(&target), ["1.21.1", "Pack", "Pack-2"]);
    drop((source, target));
    cleanup(&root);
}

#[test]
fn an_imported_pack_hides_only_a_loader_folder_its_own_install_created() {
    let root = test_root();
    let state = import_fixture(&root);
    let game = root.join("game");
    let archive = root.join("pack.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Fixture Pack",
        "files": [], "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" }
    })
    .to_string();
    write_zip_entries(&archive, &[
        ("modrinth.index.json", index.as_bytes()),
        ("overrides/config/pack.txt", b"config"),
    ]);
    set_import_install(import_fabric_install(game.clone()));
    let first = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
    assert_eq!(first.instance.version_id, "Fixture Pack");
    assert_eq!(first.instance.derived_from.as_deref(), Some(IMPORT_FABRIC));
    assert_eq!(visible_versions(&state), ["1.21.1", "Fixture Pack"], "the new loader folder is hidden");

    // Once the user shows the loader folder it is theirs: a later import
    // that reuses it leaves it visible.
    let parent = state.snapshot().unwrap().instances.into_iter().find(|record| record.version_id == IMPORT_FABRIC).unwrap();
    crate::instance_restore::restore_instance_inner(&state, &parent.id).unwrap();
    set_import_install(import_fabric_install(game.clone()));
    let second = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
    assert_eq!(second.instance.version_id, "Fixture Pack-2");
    assert_eq!(second.instance.derived_from, None);
    assert_eq!(visible_versions(&state), ["1.21.1", "Fixture Pack", "Fixture Pack-2", IMPORT_FABRIC]);
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_dependencies_record_the_installed_loader_version() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(root.path());
    let deps = BTreeMap::from([("minecraft".into(), "1.7.10".into()), ("forge".into(), "10.13.4.1614".into())]);
    set_import_install(|requested| {
        assert_eq!(requested["forge"], "10.13.4.1614");
        Ok(("1.7.10-Forge10.13.4.1614-1.7.10".into(), "forge".into(), "10.13.4.1614-1.7.10".into()))
    });
    let (_, loader, version) = tokio::runtime::Runtime::new().unwrap()
        .block_on(install_dependencies(&state, None, &deps)).unwrap();
    assert_eq!(loader, "forge");
    assert_eq!(version, "10.13.4.1614-1.7.10");
}

#[test]
fn imports_install_into_named_version_folders_with_verified_profiles() {
    let source = crate::storage::executable_source(include_str!("../modpacks.rs"));
    let (_, body) = source.split_once("async fn import_inner(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    assert!(!body.contains("instance_root("), "imports no longer use <root>/instances/<uuid>");
    assert!(body.contains("safe_join(&root, \"versions\")"));
    assert!(body.contains("pack_staging_directory("), "staging is outside versions/");
    assert!(body.contains("import_folder_name("));
    assert!(body.contains("write_instance_profile_at("));
    assert!(body.contains("verify_staged_files_controlled("), "the inventory is verified before publish");
    assert!(body.find("verify_staged_files_controlled(").unwrap() < body.find("publish_stage(&mut owned_stage, &final_dir)").unwrap());
    assert!(body.contains("build_version_instance("));
    assert!(body.contains("register_version_instance("));
    let (_, personal) = source.split_once("async fn import_personal_backup(").unwrap();
    let (personal, _) = personal.split_once("\n}").unwrap();
    assert!(!personal.contains("instance_root("));
    assert!(personal.contains("write_instance_profile_at("));
    assert!(personal.contains("build_version_instance("));
    assert!(personal.contains("register_version_instance("));
}

#[test]
fn u6_import_limits_follow_the_detected_format_not_a_launcher_backup_marker() {
    fn entry(name: &'static str, bytes: &'static [u8]) -> (&'static str, &'static [u8]) {
        (name, bytes)
    }
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let backup = entry("launcher-backup.json", br#"{"formatVersion":1,"files":[],"instance":{}}"#);
    let mmc: &[u8] = br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#;
    // Every format, each with the personal-backup marker as well. Only
    // the personal backup itself may use the 32 GiB personal limits.
    let formats = [
        ("personal", vec![backup], "personal", ""),
        ("modrinth", vec![backup, entry("modrinth.index.json", b"{}")], "modrinth", ""),
        ("curseforge", vec![backup, entry("manifest.json", br#"{"minecraft":{"version":"1.21.1"},"files":[]}"#)], "curse", ""),
        ("mcbbs-packmeta", vec![backup, entry("mcbbs.packmeta", b"{}")], "mcbbs:mcbbs.packmeta", ""),
        ("mcbbs-addons", vec![backup, entry("manifest.json", br#"{"addons":[{"id":"game","version":"1.21.1"}]}"#)], "mcbbs:manifest.json", ""),
        ("multimc", vec![backup, entry("mmc-pack.json", mmc)], "multimc", ""),
        // A wrapped Prism export from macOS: `.DS_Store` beside the folder.
        ("wrapped", vec![entry(".DS_Store", b"finder"), entry("TechPack/mmc-pack.json", mmc)], "multimc", "TechPack/"),
    ];
    let detected = |markers: &ImportMarkers| {
        let mut found = Vec::new();
        if markers.personal_only { found.push("personal".to_owned()); }
        if markers.modrinth { found.push("modrinth".to_owned()); }
        if markers.curse { found.push("curse".to_owned()); }
        if let Some(entry) = markers.mcbbs_entry { found.push(format!("mcbbs:{entry}")); }
        if markers.multimc_prefix.is_some() { found.push("multimc".to_owned()); }
        found
    };
    for (name, entries, format, prefix) in formats {
        let payloads = (0..5).map(|n| format!("{prefix}payload-{n}.bin")).collect::<Vec<_>>();
        let mut all: Vec<(&str, &[u8])> = entries;
        all.extend(payloads.iter().map(|payload| (payload.as_str(), &b""[..])));

        // Small: detected as exactly this format, inside every limit.
        let small = root.path().join(format!("{name}-small.zip"));
        write_zip_entries(&small, &all);
        let markers = inspect_import_archive(&small, None).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(detected(&markers), [format], "{name}");
        if format == "multimc" {
            assert_eq!(markers.multimc_prefix.as_deref(), Some(prefix), "{name}");
        }

        // Five 2 GiB entries: 10 GiB expanded, below the 32 GiB personal
        // ceiling but above the 8 GiB limit for every other format.
        let large = root.path().join(format!("{name}-large.zip"));
        write_zip_entries(&large, &all);
        for payload in &payloads {
            declare_uncompressed_size(&large, payload, 2 * 1024 * 1024 * 1024);
        }
        let result = inspect_import_archive(&large, None);
        if format == "personal" {
            assert!(result.unwrap().personal_only, "{name}");
        } else {
            assert_eq!(result.unwrap_err(), "ZIP 解压大小超过限制", "{name} must be refused before extraction");
        }
    }
}

#[test]
fn u6_multimc_and_prism_packs_stage_flat_and_wrapped_archives_safely() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, _) = shared_export_fixture(root.path());
    let state = Arc::new(state);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

    // 1. Flat MultiMC ZIP with instance.cfg + .minecraft/ overrides.
    let flat = root.path().join("flat-mmc.zip");
    {
        let mut zip = ZipWriter::new(fs::File::create(&flat).unwrap());
        let opts = SimpleFileOptions::default();
        zip.start_file("mmc-pack.json", opts).unwrap();
        zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.intermediary","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"},{"uid":"net.minecraftforge","version":"52.0.0","disabled":true}]}"#).unwrap();
        zip.start_file("instance.cfg", opts).unwrap();
        zip.write_all(b"InstanceType=OneSix\nname=Prism Survival\n").unwrap();
        zip.start_file(".minecraft/mods/sodium.jar", opts).unwrap();
        zip.write_all(b"mod-bytes").unwrap();
        zip.start_file(".minecraft/config/sodium.json", opts).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.finish().unwrap();
    }
    assert_eq!(find_multimc_prefix(&flat).unwrap().as_deref(), Some(""));
    let stage1 = root.path().join("stage1");
    fs::create_dir_all(&stage1).unwrap();
    let staged = rt.block_on(multimc_into(&state, &flat, &stage1, "")).unwrap();
    assert_eq!(staged.index.name, "Prism Survival");
    assert_eq!(staged.index.dependencies.get("minecraft").map(String::as_str), Some("1.21.1"));
    assert_eq!(staged.index.dependencies.get("fabric-loader").map(String::as_str), Some("0.16.10"));
    assert!(!staged.index.dependencies.contains_key("forge"));
    assert_eq!(fs::read(stage1.join("mods/sodium.jar")).unwrap(), b"mod-bytes");
    assert_eq!(fs::read(stage1.join("config/sodium.json")).unwrap(), b"{}");

    // 2. Single-folder wrapped Prism ZIP using `minecraft/` and NeoForge.
    // Real archivers add explicit directory entries; macOS also adds
    // `__MACOSX/`, which must not defeat the wrapper detection.
    let wrapped = root.path().join("wrapped-prism.zip");
    {
        let mut zip = ZipWriter::new(fs::File::create(&wrapped).unwrap());
        let opts = SimpleFileOptions::default();
        zip.add_directory("TechPack/", opts).unwrap();
        zip.add_directory("__MACOSX/", opts).unwrap();
        zip.add_directory("__MACOSX/TechPack/", opts).unwrap();
        zip.start_file("__MACOSX/TechPack/._mmc-pack.json", opts).unwrap();
        zip.write_all(b"macos metadata").unwrap();
        zip.start_file("TechPack/mmc-pack.json", opts).unwrap();
        zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.77"}]}"#).unwrap();
        zip.start_file("TechPack/minecraft/options.txt", opts).unwrap();
        zip.write_all(b"fov:0.5\n").unwrap();
        zip.finish().unwrap();
    }
    assert_eq!(find_multimc_prefix(&wrapped).unwrap().as_deref(), Some("TechPack/"));
    let stage2 = root.path().join("stage2");
    fs::create_dir_all(&stage2).unwrap();
    let staged2 = rt.block_on(multimc_into(&state, &wrapped, &stage2, "TechPack/")).unwrap();
    assert_eq!(staged2.index.name, "TechPack");
    assert_eq!(staged2.index.dependencies.get("neoforge").map(String::as_str), Some("21.1.77"));
    assert_eq!(fs::read(stage2.join("options.txt")).unwrap(), b"fov:0.5\n");

    // 3. Traversal entry in MultiMC ZIP is rejected by inspect_zip_limits_controlled.
    let evil = root.path().join("evil-mmc.zip");
    {
        let mut zip = ZipWriter::new(fs::File::create(&evil).unwrap());
        let opts = SimpleFileOptions::default();
        zip.start_file("mmc-pack.json", opts).unwrap();
        zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#).unwrap();
        zip.start_file(".minecraft/../../escape.txt", opts).unwrap();
        zip.write_all(b"nope").unwrap();
        zip.finish().unwrap();
    }
    let stage3 = root.path().join("stage3");
    fs::create_dir_all(&stage3).unwrap();
    assert!(rt.block_on(multimc_into(&state, &evil, &stage3, "")).is_err());
}

#[test]
fn u6_mcbbs_packs_stage_packmeta_and_addons_manifest_safely() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, _) = shared_export_fixture(root.path());
    let state = Arc::new(state);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

    // 1. Standard mcbbs.packmeta with overrides and optifine warning.
    let packmeta = root.path().join("mcbbs-pack.zip");
    {
        let mut zip = ZipWriter::new(fs::File::create(&packmeta).unwrap());
        let opts = SimpleFileOptions::default();
        zip.start_file("mcbbs.packmeta", opts).unwrap();
        zip.write_all(br#"{"manifestType":"minecraftModpack","manifestVersion":2,"name":"Sky Island","version":"1.2.0","addons":[{"id":"game","version":"1.20.1"},{"id":"forge","version":"47.2.0"},{"id":"optifine","version":"HD_U_I6"}]}"#).unwrap();
        zip.start_file("overrides/mods/create.jar", opts).unwrap();
        zip.write_all(b"create-mod").unwrap();
        zip.finish().unwrap();
    }
    assert_eq!(has_mcbbs_manifest(&packmeta).unwrap(), Some("mcbbs.packmeta"));
    let stage1 = root.path().join("mcbbs-stage1");
    fs::create_dir_all(&stage1).unwrap();
    let staged = rt.block_on(mcbbs_into(&state, &packmeta, &stage1, "mcbbs.packmeta", None, false)).unwrap();
    assert_eq!(staged.index.name, "Sky Island");
    assert_eq!(staged.index.version_id, "1.2.0");
    assert_eq!(staged.index.dependencies.get("minecraft").map(String::as_str), Some("1.20.1"));
    assert_eq!(staged.index.dependencies.get("forge").map(String::as_str), Some("47.2.0"));
    assert!(staged.warnings.iter().any(|w| w.contains("OptiFine")));
    assert_eq!(fs::read(stage1.join("mods/create.jar")).unwrap(), b"create-mod");

    // 2. MCBBS-style manifest.json (addons array, no mcbbs.packmeta).
    let alt = root.path().join("mcbbs-alt.zip");
    {
        let mut zip = ZipWriter::new(fs::File::create(&alt).unwrap());
        let opts = SimpleFileOptions::default();
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(br#"{"manifestVersion":2,"name":"Quilt Pack","addons":[{"id":"game","version":"1.20.4"},{"id":"quilt","version":"0.25.0"}]}"#).unwrap();
        zip.start_file("overrides/config/pack.toml", opts).unwrap();
        zip.write_all(b"ok = true\n").unwrap();
        zip.finish().unwrap();
    }
    assert_eq!(has_mcbbs_manifest(&alt).unwrap(), Some("manifest.json"));
    let stage2 = root.path().join("mcbbs-stage2");
    fs::create_dir_all(&stage2).unwrap();
    let staged2 = rt.block_on(mcbbs_into(&state, &alt, &stage2, "manifest.json", None, false)).unwrap();
    assert_eq!(staged2.index.name, "Quilt Pack");
    assert_eq!(staged2.index.dependencies.get("quilt-loader").map(String::as_str), Some("0.25.0"));
    assert_eq!(fs::read(stage2.join("config/pack.toml")).unwrap(), b"ok = true\n");

    // 3. Conflicting loaders or missing game version are rejected.
    let bad_manifest = McbbsManifest {
        manifest_type: "minecraftModpack".into(),
        manifest_version: 2,
        name: "Bad".into(),
        version: "1.0".into(),
        addons: vec![
            McbbsAddon { id: "game".into(), version: "1.20.1".into() },
            McbbsAddon { id: "fabric".into(), version: "0.15.0".into() },
            McbbsAddon { id: "forge".into(), version: "47.2.0".into() },
        ],
        files: Vec::new(),
    };
    assert!(mcbbs_dependencies(&bad_manifest).is_err());
}

fn shared_export_fixture(root: &Path) -> (LauncherState, Instance) {
    let profile = root.join("profile");
    let game = root.join("game");
    fs::create_dir(&profile).unwrap();
    fs::create_dir(&game).unwrap();
    for (name, content) in [
        (
            ".launcher-pack.json",
            r#"{"dependencies":{"minecraft":"1.21.1"}}"#,
        ),
        ("config/ordinary.toml", "volume=20"),
        ("config/account-token.json", "inert test fixture"),
        ("saves/Example/level.dat", "test save"),
    ] {
        let path = game.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let instance = Instance {
        id: "shared-test".into(),
        name: "Shared test".into(),
        version_id: "1.21.1".into(),
        game_directory: game.to_string_lossy().into_owned(),
        ..Instance::default()
    };
    let state = LauncherState::test_fixture(
        profile,
        crate::models::Persisted {
            config: crate::models::Config {
                game_directory: root.to_string_lossy().into_owned(),
                ..Default::default()
            },
            instances: vec![instance.clone()],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    (state, instance)
}

#[test]
fn shared_export_rejects_an_oversized_index_before_publication() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = Path::new(&instance.game_directory);
    let output = fixture.path().join("shared.mrpack");
    let options = SharedExportOptions::default();
    let plan = block_on(build_shared_export_plan(&state, &instance, root, options)).unwrap();
    let error = block_on(export_confirmed_shared_pack(
        &state, &instance, &output, Some("a".repeat(MAX_METADATA)), options, &plan.preview.fingerprint,
    )).err().expect("an index larger than 16 MiB cannot be imported");
    assert!(!output.exists());
    let error = crate::errors::expected(error);
    assert_eq!(error.code, "instance.exportSizeLimit");
    assert_eq!(error.params["limit"], "16 MiB");
    assert_eq!(error.params["size"], 17);
}

#[test]
fn shared_export_reports_the_archive_limit_and_rounded_size() {
    let cap = 2 * 1024 * 1024 * 1024;
    check_export_size(cap, MAX_ARCHIVE_BYTES).unwrap();
    let error = crate::errors::expected(check_export_size(cap + 1, MAX_ARCHIVE_BYTES).unwrap_err());
    assert_eq!(error.code, "instance.exportSizeLimit");
    assert_eq!(error.params["limit"], "2 GiB");
    assert_eq!(error.params["size"], 2049);
}

#[test]
fn shared_export_checks_the_finished_archive_before_publication() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = Path::new(&instance.game_directory);
    fs::write(root.join("saves/Example/level.dat"), vec![0; 4 * 1024 * 1024]).unwrap();
    let output = fixture.path().join("shared.mrpack");
    let options = SharedExportOptions { include_saves: true, ..Default::default() };
    let plan = block_on(build_shared_export_plan(&state, &instance, root, options)).unwrap();
    let error = block_on(export_confirmed_shared_pack(
        &state, &instance, &output, None, options, &plan.preview.fingerprint,
    )).err().expect("the importer's compression ratio limit must apply");
    assert!(error.contains("压缩比例"), "{error}");
    assert!(!output.exists());
    assert!(top_level_files(fixture.path()).is_empty());
}

#[test]
fn shared_export_cancelled_during_final_inventory_does_not_publish() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = crate::storage::canonical_game_directory(Path::new(&instance.game_directory)).unwrap();
    let output = fixture.path().join("shared.mrpack");
    let options = SharedExportOptions { include_saves: true, ..Default::default() };
    let plan = block_on(build_shared_export_plan(&state, &instance, &root, options)).unwrap();
    let task = state.control.begin("export", &instance.id, "export").unwrap();
    let entry = root.join("saves/Example/level.dat");
    let cancel = state.clone();
    hook(&entry, "entry", || {});
    hook(&entry, "entry", move || cancel.control.cancel(&task));
    let result = block_on(export_confirmed_shared_pack(
        &state, &instance, &output, None, options, &plan.preview.fingerprint,
    ));
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(!output.exists());
    assert!(top_level_files(fixture.path()).is_empty());
}

#[test]
fn a3_shared_pack_omits_scratch_from_preview_fingerprint_and_archive() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = Path::new(&instance.game_directory);
    let scratch = root.join(".launcher-temp/run-c6792868-d4ed-42d8-a6fc-4251c8726903");
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("launcher.args"), b"runtime before approval").unwrap();
    fs::create_dir_all(root.join("config/.launcher-temp")).unwrap();
    fs::write(root.join("config/.launcher-temp/preserved.toml"), b"volume=10").unwrap();
    let output = fixture.path().join("scoped.mrpack");
    let options = SharedExportOptions {
        include_configs: true,
        ..Default::default()
    };

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let approved = build_shared_export_plan(&state, &instance, root, options)
                .await
                .unwrap()
                .preview;
            assert!(approved
                .excluded_files
                .iter()
                .all(|file| !file.path.starts_with(".launcher-temp/")));
            assert_eq!(
                approved.bundled_files,
                [
                    "modrinth.index.json",
                    "overrides/config/.launcher-temp/preserved.toml",
                    "overrides/config/ordinary.toml",
                ]
            );
            fs::write(scratch.join("launcher.args"), b"runtime after approval").unwrap();
            let result = export_confirmed_shared_pack(
                &state,
                &instance,
                &output,
                None,
                options,
                &approved.fingerprint,
            )
            .await
            .unwrap();
            assert_eq!(result.override_files, 2);
            let mut zip = ZipArchive::new(fs::File::open(output).unwrap()).unwrap();
            let mut entries = (0..zip.len())
                .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
                .collect::<Vec<_>>();
            entries.sort_unstable();
            assert_eq!(entries, approved.bundled_files);
        });
}

#[test]
fn pending_operations_refuse_shared_export_before_inventory() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let folder = state.data_dir.join("instance-backups").join(&instance.id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("restore-in-progress.json"), b"unfinished").unwrap();
    let result = tokio::runtime::Runtime::new().unwrap().block_on(build_shared_export_plan(
        &state, &instance, Path::new(&instance.game_directory), SharedExportOptions::default(),
    ));
    assert_eq!(result.err().as_deref(), Some(crate::errors::RESTORE_PENDING));
}

#[test]
fn a4_same_root_blocks_shared_export_before_any_archive_is_created() {
    let fixture = crate::state::SameRootFixture::new();
    fs::write(
        fixture.game.join(".launcher-pack.json"),
        r#"{"dependencies":{"minecraft":"1.21.1"}}"#,
    )
    .unwrap();
    let output_parent = fixture.root().join("export");
    let output = output_parent.join("shared.mrpack");
    let options = SharedExportOptions::default();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let approved = build_shared_export_plan(
                &fixture.state,
                &fixture.instance,
                &fixture.game,
                options,
            )
            .await
            .unwrap();
            fixture.mark_running();
            let error = export_confirmed_shared_pack(
                &Arc::new(fixture.state),
                &fixture.instance,
                &output,
                None,
                options,
                &approved.preview.fingerprint,
            )
            .await
            .err()
            .expect("the same game directory must block export");
            assert_eq!(crate::errors::expected(error).code, "instance.running");
            assert!(!output_parent.exists(), "no final or temporary archive");
        });
}

#[test]
fn h11_shared_export_plan_lists_actual_default_and_opt_in_files() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let root = Path::new(&instance.game_directory);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let plan =
            build_shared_export_plan(&state, &instance, root, SharedExportOptions::default())
                .await
                .unwrap();
        assert_eq!(plan.preview.bundled_files, ["modrinth.index.json"]);
        assert!(plan.preview.download_references.is_empty());
        assert_eq!(
            plan.preview
                .excluded_files
                .iter()
                .map(|file| (file.path.as_str(), file.reason))
                .collect::<Vec<_>>(),
            [
                (".launcher-pack.json", "notSelected"),
                ("config/account-token.json", "credentialName"),
                ("config/ordinary.toml", "notSelected"),
                ("saves/Example/level.dat", "notSelected"),
            ]
        );

        let with_configs = build_shared_export_plan(
            &state,
            &instance,
            root,
            SharedExportOptions {
                include_configs: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            with_configs.preview.bundled_files,
            ["modrinth.index.json", "overrides/config/ordinary.toml"]
        );
        assert!(with_configs
            .preview
            .excluded_files
            .iter()
            .any(|file| file.path == "config/account-token.json"
                && file.reason == "credentialName"));
        assert_ne!(with_configs.preview.fingerprint, plan.preview.fingerprint);
    });
}

#[test]
fn h11_shared_export_rejects_stale_fingerprint_then_writes_reconfirmed_content() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = Path::new(&instance.game_directory);
    let output = fixture.path().canonicalize().unwrap().join("shared.mrpack");
    let options = SharedExportOptions {
        include_configs: true,
        ..Default::default()
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let approved = build_shared_export_plan(&state, &instance, root, options)
            .await
            .unwrap()
            .preview;
        // The file contents change without any change in path or length.
        fs::write(root.join("config/ordinary.toml"), "volume=21").unwrap();
        let failure = export_confirmed_shared_pack(
            &state,
            &instance,
            &output,
            None,
            options,
            &approved.fingerprint,
        )
        .await
        .err()
        .expect("a stale confirmation must reject the export");
        assert_eq!(failure, "instance.exportPreviewChanged");
        assert!(!output.exists());
        assert!(fs::read_dir(fixture.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".mrpack-export-")
        }));

        let refreshed = build_shared_export_plan(&state, &instance, root, options)
            .await
            .unwrap()
            .preview;
        assert_ne!(refreshed.fingerprint, approved.fingerprint);
        let result = export_confirmed_shared_pack(
            &state,
            &instance,
            &output,
            None,
            options,
            &refreshed.fingerprint,
        )
        .await
        .unwrap();
        assert_eq!(result.download_files, 0);
        assert_eq!(result.override_files, 1);
        let mut zip = ZipArchive::new(fs::File::open(output).unwrap()).unwrap();
        assert_eq!(zip.len(), 2);
        let mut index = String::new();
        zip.by_name("modrinth.index.json")
            .unwrap()
            .read_to_string(&mut index)
            .unwrap();
        let index: Value = serde_json::from_str(&index).unwrap();
        assert_eq!(index["dependencies"]["minecraft"], "1.21.1");
        let mut contents = String::new();
        zip.by_name("overrides/config/ordinary.toml")
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "volume=21");
    });
}

#[test]
fn portable_exports_use_the_current_loader_and_keep_the_update_baseline() {
    let owned = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = owned.path();
    let state = import_fixture(root);
    let game = root.join("game");
    let folder = game.join("versions/Pack");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
    fs::write(game.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
    fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "launcherMetadata":{"loader":"fabric","loaderVersion":"0.16.10"}}"#).unwrap();
    let baseline = r#"{"formatVersion":2,"dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#;
    let lock = folder.join(".launcher-pack.json");
    fs::write(&lock, baseline).unwrap();
    let record = crate::instance_scan::build_version_instance(
        "Pack", "Pack", &folder, game.to_str().unwrap(), "fabric", "0.16.10",
    ).unwrap();
    let instance = crate::instance_scan::register_version_instance(&state, record).unwrap();
    let personal = root.join("Pack.zip");
    let shared = root.join("Pack.mrpack");
    block_on(async {
        let exporter = state.clone();
        let id = instance.id.clone();
        let path = personal.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || crate::instance_export::export_zip_inner(&exporter, &id, &path))
            .await.unwrap().unwrap();
        let options = SharedExportOptions::default();
        let plan = build_shared_export_plan(&state, &instance, &folder, options).await.unwrap();
        export_confirmed_shared_pack(&state, &instance, &shared, None, options, &plan.preview.fingerprint)
            .await.unwrap();
    });
    for (archive, name) in [(personal, "launcher-backup.json"), (shared, "modrinth.index.json")] {
        let manifest: Value = zip_json(&archive, name).unwrap();
        assert_eq!(manifest["dependencies"], json!({"minecraft":"1.21.1","fabric-loader":"0.16.10"}), "{name}");
    }
    assert_eq!(fs::read_to_string(lock).unwrap(), baseline);
}

#[test]
fn portable_export_can_use_live_libraries_when_the_lock_is_damaged() {
    let owned = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(owned.path());
    let game = owned.path().join("other-game");
    let folder = game.join("versions/Pack");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
    fs::write(game.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
    fs::write(folder.join(".launcher-pack.json"), "{").unwrap();
    fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#).unwrap();
    let instance = crate::instance_scan::build_version_instance(
        "Pack", "Pack", &folder, game.to_str().unwrap(), "fabric", "",
    ).unwrap();
    let deps = instance_dependencies(&state, &instance).unwrap();
    assert_eq!(deps["fabric-loader"], "0.16.10");
    fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1"}"#).unwrap();
    assert!(instance_dependencies(&state, &instance).is_err(), "unknown loader build");
    fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "launcherMetadata":{"loader":"optifine","loaderVersion":"HD_U_J1"}}"#).unwrap();
    let deps = instance_dependencies(&state, &instance).unwrap();
    assert_eq!(deps, BTreeMap::from([("minecraft".to_owned(), "1.21.1".to_owned())]), "no format names OptiFine");
}

#[test]
fn jar_children_use_the_merged_parent_for_resources_and_export() {
    let owned = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let state = import_fixture(owned.path());
    let game = owned.path().join("game");
    let folder = game.join("versions/Pack");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(game.join("versions/Base")).unwrap();
    fs::write(game.join("versions/Base/Base.json"), json!({
        "id": "Base", "clientVersion": "1.20.4", "mainClass": "loader.Main",
        "arguments": {"game": ["--username", "${auth_player_name}"]},
        "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}]
    }).to_string()).unwrap();
    fs::write(folder.join("Pack.json"), r#"{"id":"Pack","jar":"Base","libraries":[]}"#).unwrap();
    let instance = crate::instance_scan::build_version_instance(
        "Pack", "Pack", &folder, game.to_str().unwrap(), "vanilla", "",
    ).unwrap();
    assert_eq!(crate::version_context::minecraft_context(&game, "Pack").unwrap(), ("1.20.4".into(), Some("fabric".into())));
    assert_eq!(instance_dependencies(&state, &instance).unwrap(), BTreeMap::from([
        ("minecraft".into(), "1.20.4".into()), ("fabric-loader".into(), "0.16.9".into()),
    ]));
}

#[test]
fn a_complete_version_exports_the_minecraft_and_loader_versions_it_contains() {
    for (loader, key, version, arguments, libraries) in [
        ("fabric", "fabric-loader", "0.15.11", json!([]), json!([{"name":"net.fabricmc:fabric-loader:0.15.11"}])),
        ("fabric", "fabric-loader", "0.16.9", json!([]), json!([
            {"name":"net.fabricmc:fabric-loader:0.15.11"},
            {"name":"net.fabricmc:fabric-loader:0.17.0", "rules":[{"action":"allow", "os":{"name":"linux"}}]},
            {"name":"net.fabricmc:fabric-loader:0.16.9"}
        ])),
        ("forge", "forge", "43.5.2", json!(["--fml.forgeVersion", "43.5.2"]), json!([{"name":"net.minecraftforge:fmlloader:1.20.4-43.5.2"}])),
        ("neoforge", "neoforge", "20.4.80", json!(["--fml.neoForgeVersion", "20.4.80"]), json!([{"name":"net.neoforged:bus:8.0.5"}])),
    ] {
        let owned = crate::staging::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(owned.path());
        let game = owned.path().join("game");
        let folder = game.join("versions/My Pack");
        fs::create_dir_all(&folder).unwrap();
        let mut game_arguments = vec![json!("--username"), json!("${auth_player_name}")];
        game_arguments.extend(arguments.as_array().unwrap().iter().cloned());
        fs::write(folder.join("My Pack.json"), json!({
            "id": "My Pack", "clientVersion": "1.20.4", "mainClass": "loader.Main",
            "arguments": { "game": game_arguments }, "libraries": libraries,
        }).to_string()).unwrap();
        let expected = BTreeMap::from([
            ("minecraft".to_owned(), "1.20.4".to_owned()), (key.to_owned(), version.to_owned()),
        ]);
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let registered = || state.snapshot().unwrap().instances.into_iter()
            .find(|instance| instance.version_id == "My Pack").unwrap();
        let instance = registered();
        assert_eq!((instance.loader.as_str(), instance.loader_version.as_str()), (loader, version));
        assert_eq!(instance_dependencies(&state, &instance).unwrap(), expected, "{loader}");

        // A record from before the version was known catches up.
        state.update(|data| {
            for instance in &mut data.instances {
                instance.loader_version.clear();
            }
            Ok(())
        }).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        assert_eq!(registered().loader_version, version, "{loader}");
    }
}

#[test]
fn local_v1_pack_lock_remains_readable() {
    let root = test_root();
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    let owned = crate::staging::StagingDirectory::create(root).unwrap();
    let (state, instance) = shared_export_fixture(owned.path());
    fs::write(
        Path::new(&instance.game_directory).join(".launcher-pack.json"),
        r#"{"formatVersion":1,"name":"Legacy pack","dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.10"}}"#,
    )
    .unwrap();
    assert_eq!(
        instance_dependencies(&state, &instance).unwrap(),
        BTreeMap::from([
            ("minecraft".into(), "1.21.1".into()),
            ("fabric-loader".into(), "0.16.10".into()),
        ]),
    );
}

#[test]
fn import_lock_v2_records_verified_files_final_overrides_and_online_provenance() {
    tauri::async_runtime::block_on(async {
        let root = test_root();
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        let owned = crate::staging::StagingDirectory::create(root).unwrap();
        let root = owned.path();
        let (state, _) = shared_export_fixture(root);
        let state = Arc::new(state);
        let cache = state.data_dir.join("pack-cache");
        fs::create_dir(&cache).unwrap();
        let mut entries = Vec::new();
        for (path, client, contents) in [
            ("mods/required.jar", "required", &b"required bytes"[..]),
            ("mods/optional.jar", "optional", &b"optional bytes"[..]),
            ("mods/unsupported.jar", "unsupported", &b"server-only bytes"[..]),
            ("config/replaced.toml", "required", &b"remote config"[..]),
        ] {
            let sha1 = format!("{:x}", Sha1::digest(contents));
            let sha512 = format!("{:x}", Sha512::digest(contents));
            if client != "unsupported" {
                fs::write(cache.join(format!("{sha512}.bin")), contents).unwrap();
            }
            entries.push(json!({"path": path, "hashes": {"sha1": sha1, "sha512": sha512},
                "downloads": [], "fileSize": contents.len(), "env": {"client": client}}));
        }
        let archive = root.join("test.mrpack");
        let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("modrinth.index.json", options).unwrap();
        zip.write_all(&serde_json::to_vec(&json!({"formatVersion": 1, "game": "minecraft",
            "versionId": "local-index-version", "name": "Fixture pack", "files": entries,
            "dependencies": {"minecraft": "1.21.1"}})).unwrap()).unwrap();
        for (path, bytes) in [
            ("overrides/config/replaced.toml", &b"shared config"[..]),
            ("client-overrides/config/replaced.toml", &b"client config"[..]),
            ("overrides/config/shared.toml", &b"shared only"[..]),
        ] {
            zip.start_file(path, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        let origin = PackOrigin::Modrinth {
            project_id: "test-project".into(),
            version_id: "test-version".into(),
            version_number: "2.0.0".into(),
        };
        for (include_optional, origin) in [(false, Some(&origin)), (true, None)] {
            let stage = root.join(if include_optional { "local" } else { "online" });
            fs::create_dir(&stage).unwrap();
            let staged = mrpack_into(&state, &archive, &stage, include_optional).await.unwrap();
            let inventory = crate::file_inventory::collect_files_controlled(&stage, None).unwrap();
            write_import_lock(&stage, &staged, origin, &inventory, include_optional).unwrap();
            let lock: Value = serde_json::from_slice(&fs::read(stage.join(".launcher-pack.json")).unwrap()).unwrap();
            assert_eq!(lock["formatVersion"], 2);
            assert_eq!(lock["name"], "Fixture pack");
            assert_eq!(lock["dependencies"], json!({"minecraft": "1.21.1"}));
            if origin.is_some() {
                assert_eq!(lock["source"], json!({"kind": "modrinth", "projectId": "test-project",
                    "versionId": "test-version", "versionNumber": "2.0.0"}));
            } else {
                assert!(lock.get("source").is_none());
            }
            let mut expected = Vec::new();
            for &i in if include_optional { &[1usize, 0][..] } else { &[0usize][..] } {
                let entry = &entries[i];
                expected.push(json!({"path": entry["path"], "sha1": entry["hashes"]["sha1"],
                    "sha512": entry["hashes"]["sha512"], "size": entry["fileSize"]}));
            }
            assert_eq!(lock["files"], json!(expected));
            let mut overrides = lock["overrides"].as_array().unwrap().clone();
            overrides.sort_by(|a,b| a["relative"].as_str().cmp(&b["relative"].as_str()));
            assert_eq!(overrides, vec![
                json!({"relative": "config/replaced.toml", "sha256": format!("{:x}", sha2::Sha256::digest(b"client config")), "size": 13}),
                json!({"relative": "config/shared.toml", "sha256": format!("{:x}", sha2::Sha256::digest(b"shared only")), "size": 11}),
            ]);
        }
    });
}

#[test]
fn c1_lock_keeps_only_downloads_whose_staged_bytes_still_match() {
    let root = test_root();
    fs::create_dir_all(root.join("mods")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    let write = |relative: &str, bytes: &[u8]| fs::write(root.join(relative), bytes).unwrap();
    write("mods/kept.jar", b"kept bytes");
    // Same name and size as a receipt, different bytes: for example an override
    // written through another spelling of the path, or a later change in the stage.
    write("mods/changed.jar", b"changed bytes");
    // Same name, different size.
    write("mods/resized.jar", b"resized");
    // Matching bytes, but an override layer wrote this path.
    write("config/same.toml", b"same bytes");
    // Matching bytes under a name shaped like an 8.3 alias.
    write("mods/ABCDEF~1.JAR", b"short name");
    let receipt = |path: &str, bytes: &[u8]| LockedPackFile {
        path: path.into(),
        sha1: format!("{:x}", Sha1::digest(bytes)),
        sha512: format!("{:x}", Sha512::digest(bytes)),
        size: bytes.len() as u64,
        project_id: None,
        file_id: None,
        sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
    };
    let staged = StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "fixture".into(),
            name: "Fixture".into(),
            summary: None,
            files: Vec::new(),
            dependencies: BTreeMap::from([("minecraft".into(), "1.21.1".into())]),
        },
        downloaded: 2,
        skipped: 0,
        warnings: Vec::new(),
        files: vec![
            receipt("mods/kept.jar", b"kept bytes"),
            receipt("mods/changed.jar", b"CHANGED BYTES"),
            receipt("mods/resized.jar", b"resized and longer"),
            receipt("config/same.toml", b"same bytes"),
            receipt("mods/ABCDEF~1.JAR", b"short name"),
        ],
        override_paths: HashSet::from(["config/same.toml".to_string()]),
    };
    let inventory = crate::file_inventory::collect_files_controlled(&root, None).unwrap();
    write_import_lock(&root, &staged, None, &inventory, false).unwrap();
    let lock: Value =
        serde_json::from_slice(&fs::read(root.join(".launcher-pack.json")).unwrap()).unwrap();
    cleanup(&root);
    let files: Vec<_> = lock["files"].as_array().unwrap().iter().map(|f| f["path"].clone()).collect();
    assert_eq!(files, vec![json!("mods/kept.jar")]);
    assert!(lock["files"][0].get("sha256").is_none(), "the lock format is unchanged");
    let mut overrides = lock["overrides"].as_array().unwrap().clone();
    overrides.sort_by(|a, b| a["relative"].as_str().cmp(&b["relative"].as_str()));
    let entry = |relative: &str, bytes: &[u8]| {
        json!({"relative": relative, "size": bytes.len(),
            "sha256": format!("{:x}", sha2::Sha256::digest(bytes))})
    };
    assert_eq!(
        overrides,
        vec![
            entry("config/same.toml", b"same bytes"),
            entry("mods/ABCDEF~1.JAR", b"short name"),
            entry("mods/changed.jar", b"changed bytes"),
            entry("mods/resized.jar", b"resized"),
        ]
    );
}

#[test]
fn c1_short_name_shapes() {
    for path in ["mods/ABCDEF~1.JAR", "PROGRA~2/x.jar", "a~10", "mods/x~1y.jar"] {
        assert!(short_name_shaped(path), "{path}");
    }
    for path in ["mods/a~b.jar", "mods/name~.jar", "mods/plain-1.jar", "~"] {
        assert!(!short_name_shaped(path), "{path}");
    }
}

#[test]
fn c2_imports_refuse_before_staging_while_a_game_from_the_root_runs() {
    let source = crate::storage::executable_source(include_str!("../modpacks.rs"));
    let body = |name: &str| {
        let (_, rest) = source.split_once(name).unwrap();
        rest.split_once("\n}").unwrap().0.to_owned()
    };
    let import = body("async fn import_inner(");
    let guard = import.find("crate::instance_guards::require_install_root_stopped(state, &state.snapshot()?.config)?;").unwrap();
    assert!(guard < import.find("inspect_import_archive(").unwrap());
    assert!(guard < import.find("pack_staging_directory(&root)?").unwrap());
    // The shared inspection applies the ZIP limits before detection decides
    // which import branch (and which budget) the archive belongs to.
    let inspect = body("fn inspect_import_archive(");
    assert!(inspect.contains("inspect_zip_limits_controlled("));
    // The guarded command takes the operation lock, then runs the shared
    // body; a retried install reaches the same body behind the lock.
    let online = body("async fn run_modrinth_modpack_command<");
    assert!(online.contains(".once(request_id, async {"), "the command is guarded by the request ledger");
    assert!(online.find("state.operation.lock().await").unwrap() < online.find("install.await").unwrap());
    assert!(online.contains("result.map_err(crate::errors::expected)"), "the code reaches the UI");
    assert!(online.find("drop(_operation)").unwrap() < online.find("spawn_project_icon(").unwrap());
    let command = body("pub async fn install_modrinth_modpack(");
    assert!(command.contains("install_modrinth_modpack_body("));
    assert!(command.contains("run_modrinth_modpack_command("));
    let queued = body("pub(crate) async fn run_queued_modpack(");
    assert!(queued.find(".run_queued(&state.operation, &task,").unwrap() < queued.find("install_modrinth_modpack_body(").unwrap());
    // Both paths clear the retry of a failure that kept files, and a failed
    // retry reaches the log as a failed loader retry does.
    let forget_online = "forget_retry_when_kept(state, &task, &result);";
    let forget = "forget_retry_when_kept(&state, &task, &result);";
    assert!(online.find("install.await").unwrap() < online.find(forget_online).unwrap());
    assert!(online.find(forget_online).unwrap() < online.find(".finish_with_result(&task,").unwrap());
    assert!(queued.find("install_modrinth_modpack_body(").unwrap() < queued.find(forget).unwrap());
    let logged = queued.find("if let Some(Err(error)) = result {").unwrap();
    assert!(queued[logged..].contains("crate::launcher_log::log(&app, &state, \"error\", error);"));
    let shared = body("async fn install_modrinth_modpack_body(");
    let guard = shared.find("crate::instance_guards::require_install_root_stopped(&state, &state.snapshot()?.config)?;").unwrap();
    // The journal's ids are checked before the guard and before any URL uses them.
    let ids = [shared.find("identifier(project_id)?;").unwrap(), shared.find("identifier(modpack_version_id)?;").unwrap()];
    assert!(ids.iter().all(|&index| index < guard && index < shared.find("format!(\"{API}/").unwrap()));
    assert!(guard < shared.find("fetch_verified(").unwrap());
    let loaders = crate::storage::executable_source(include_str!("../loader_commands.rs"));
    let (_, loader) = loaders.split_once("pub async fn install_loader(").unwrap();
    let (loader, _) = loader.split_once("\n}").unwrap();
    assert!(loader.contains("request_ledger"), "the loader command is guarded");
    assert!(loader.contains("result.map_err(crate::errors::expected)"), "the code reaches the UI");
}

#[test]
fn c1_online_install_sweeps_guards_and_verifies_the_staged_copy() {
    let source = crate::storage::executable_source(concat!(
        include_str!("../modpacks.rs"),
        include_str!("../pack_files.rs"),
    ));
    let (_, body) = source.split_once("async fn install_modrinth_modpack_body(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    let sweep = body.find("sweep_pack_downloads(&directory,").unwrap();
    let guard = body.find("let _downloaded = RemoveOnDrop(archive.clone());").unwrap();
    let fetch = body.find("fetch_verified(").unwrap();
    let import = body.find("import_inner(").unwrap();
    assert!(sweep < guard && guard < fetch && fetch < import);
    let (_, fetch) = source.split_once("async fn fetch_verified(").unwrap();
    let (fetch, _) = fetch.split_once("\n}").unwrap();
    // Both the cache hit and the download stage through stage_copy, which
    // ends by verifying the staged copy.
    assert_eq!(fetch.matches("stage_copy(&state.control, &cache, target, ").count(), 2);
    assert!(fetch.contains("stage_copy(&state.control, &cache, target, false, &matches)") && fetch.contains("stage_copy(&state.control, &cache, target, true, &matches)"));
    assert!(!fetch.contains("staged_receipt("), "the receipt comes from stage_copy");
    let (_, stage) = source.split_once("async fn stage_copy(").unwrap();
    let (stage, _) = stage.split_once("\n}").unwrap();
    assert!(stage.trim_end().ends_with("staged_receipt(control, target, downloaded, matches).await"));
    assert_eq!(stage.matches("staged_receipt(").count(), 1);
    assert!(!stage.contains("VerifiedPackFile::receipt("), "stage_copy takes its receipt only from the staged copy");
    assert!(stage.contains("part.publish_new(target)"), "the stage never replaces a file");
    assert!(!fetch.contains("VerifiedPackFile::receipt("));
}

#[test]
fn c1_pack_download_sweep_and_guard_remove_only_launcher_archives() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let ours = root.join(format!("{}.mrpack", uuid::Uuid::new_v4()));
    let user = root.join("my-pack.mrpack");
    let other = root.join(format!("{}.zip", uuid::Uuid::new_v4()));
    // The copy stage_copy was making when the launcher stopped, and a look-alike.
    let stage = root.join(format!(".pack-stage-{}.part", uuid::Uuid::new_v4()));
    let foreign = root.join(".pack-stage-notauuid.part");
    for path in [&ours, &user, &other, &stage, &foreign] {
        fs::write(path, b"archive").unwrap();
    }
    sweep_pack_downloads(&root, std::time::Duration::from_secs(24 * 60 * 60));
    let young_kept = ours.is_file() && stage.is_file() && other.is_file();
    sweep_pack_downloads(&root, std::time::Duration::ZERO);
    let guarded = root.join("guarded.mrpack");
    fs::write(&guarded, b"archive").unwrap();
    drop(RemoveOnDrop(guarded.clone()));
    let kept = [young_kept, ours.exists(), stage.exists(), user.is_file(), other.is_file(), foreign.is_file(), guarded.exists()];
    cleanup(&root);
    assert_eq!(kept, [true, false, false, true, false, true, false]);
}

#[test]
fn c1_staged_receipt_rejects_and_removes_a_copy_that_does_not_match() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let target = root.join("file.jar");
    fs::write(&target, b"tampered").unwrap();
    let control = crate::downloads::DownloadControl::default();
    let error = block_on(staged_receipt(&control, &target, false, |values| values.2 == 8 && values.0 == "0".repeat(40)));
    let removed = !target.exists();
    fs::write(&target, b"expected").unwrap();
    let sha1 = format!("{:x}", Sha1::digest(b"expected"));
    let receipt = block_on(staged_receipt(&control, &target, true, |values| values.0 == sha1)).unwrap();
    cleanup(&root);
    assert!(error.is_err() && removed);
    assert!(receipt.downloaded);
    assert_eq!(receipt.sha256, format!("{:x}", sha2::Sha256::digest(b"expected")));
}

fn test_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/modpack-tests")
        .join(uuid::Uuid::new_v4().to_string())
}
fn cleanup(path: &Path) {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/modpack-tests");
    assert!(
        path.is_absolute()
            && path.starts_with(parent)
            && path.file_name().unwrap().to_string_lossy().len() == 36
    );
    fs::remove_dir_all(path).unwrap();
}
fn archive(path: &Path, name: &str, mode: Option<u32>) {
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    let mut options =
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    if let Some(mode) = mode {
        options = options.unix_permissions(mode);
    }
    zip.start_file(name, options).unwrap();
    zip.write_all(b"file").unwrap();
    zip.finish().unwrap();
}
#[test]
fn zip_traversal_and_windows_device_names_are_rejected_before_writes() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    for name in [
        "../escape.txt",
        "overrides/../../escape.txt",
        "C:/escape.txt",
        "overrides/CON.txt",
        "overrides/dir\\escape.txt",
    ] {
        let zip = root.join("bad.zip");
        archive(&zip, name, None);
        assert!(inspect_zip(&zip).is_err(), "{name}");
    }
    assert!(!root.parent().unwrap().join("escape.txt").exists());
    cleanup(&root);
}
#[test]
fn reserved_windows_destination_declines_entire_pack_before_touching_staging() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let pack = root.join("pack.zip");
    let stage = root.join("stage");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("existing.txt"), b"preserved").unwrap();
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(fs::File::create(&pack).unwrap());
    for member in ["overrides/ordinary.txt", "overrides/AUX.txt"] {
        zip.start_file(member, options).unwrap();
        zip.write_all(b"inert fixture").unwrap();
    }
    zip.finish().unwrap();
    assert!(extract_zip_layer(&pack, &stage, "overrides/", &[]).is_err());
    let files = fs::read_dir(&stage).unwrap().map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(files, [std::ffi::OsString::from("existing.txt")]);
    assert_eq!(fs::read(stage.join("existing.txt")).unwrap(), b"preserved");
    cleanup(&root);
}
#[test]
fn client_overrides_take_precedence_in_a_new_staging_directory() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let path = root.join("pack.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in [
        ("overrides/config/settings.txt", "common"),
        ("client-overrides/config/settings.txt", "client"),
        ("server-overrides/config/settings.txt", "server"),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let stage = root.join("new");
    fs::create_dir_all(&stage).unwrap();
    extract_zip_layer(&path, &stage, "overrides/", &[]).unwrap();
    extract_zip_layer(&path, &stage, "client-overrides/", &[]).unwrap();
    assert_eq!(
        fs::read_to_string(stage.join("config/settings.txt")).unwrap(),
        "client"
    );
    cleanup(&root);
}
#[test]
fn incoming_packs_refuse_unsupported_forge_before_processing_members() {
    let root = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(root.path());
    c12_save_key(&state);
    let api = RangeServer::new(vec![c12_json(json!({"data": []})); 2]);
    let _endpoints = c12_endpoints(&state, &api);
    let archive = root.path().join("pack.zip");
    let stage = root.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let index = json!({
        "formatVersion":1, "game":"minecraft", "versionId":"1", "name":"Pack",
        "dependencies":{"minecraft":"1.7.10", "forge":"10.13.0.1150"},
        "files":[{"path":"mods/required.jar", "hashes":{}, "downloads":[], "fileSize":1}]
    });
    let manifest = json!({
        "manifestType":"minecraftModpack", "manifestVersion":1, "name":"Pack",
        "minecraft":{"version":"1.7.10", "modLoaders":[{"id":"forge-10.13.0.1150"}]},
        "addons":[{"id":"game","version":"1.7.10"}, {"id":"forge","version":"10.13.0.1150"}],
        "files":[{"projectID":1, "fileID":2}]
    });
    let mmc = json!({"formatVersion":1, "components":[
        {"uid":"net.minecraft","version":"1.7.10"}, {"uid":"net.minecraftforge","version":"10.13.0.1150"}
    ]});
    write_zip_entries(&archive, &[
        ("modrinth.index.json", index.to_string().as_bytes()),
        ("manifest.json", manifest.to_string().as_bytes()),
        ("mcbbs.packmeta", manifest.to_string().as_bytes()),
        ("mmc-pack.json", mmc.to_string().as_bytes()),
        (".minecraft/mods/required.jar", b"mod"),
    ]);
    let errors = [
        block_on(mrpack_into(&state, &archive, &stage, false)).err(),
        block_on(curse_into(&state, &archive, &stage, None, false)).err(),
        block_on(mcbbs_into(&state, &archive, &stage, "mcbbs.packmeta", None, false)).err(),
        block_on(multimc_into(&state, &archive, &stage, "")).err(),
    ];
    assert_eq!(errors.each_ref().map(Option::as_deref), [Some(crate::errors::loaders::LOADER_BUILD_UNSUPPORTED); 4]);
    assert_eq!(api.count(), 0);
    assert!(fs::read_dir(stage).unwrap().next().is_none());
}

#[test]
fn unsupported_and_multiple_loaders_never_silently_fall_back_to_vanilla() {
    assert!(dependencies(&BTreeMap::from([
        ("minecraft".into(), "1.21.1".into()),
        ("unknown-loader".into(), "1".into())
    ]))
    .is_err());
    assert!(dependencies(&BTreeMap::from([
        ("minecraft".into(), "1.21.1".into()),
        ("fabric-loader".into(), "0.16".into()),
        ("forge".into(), "52".into())
    ]))
    .is_err());
    assert!(allowed_download("https://cdn.modrinth.com.evil.example/file.jar").is_err());
}
#[test]
fn official_index_uses_version_id_and_rejects_alias_only_metadata() {
    let index = PackIndex {
        format_version: 1,
        game: "minecraft".into(),
        version_id: "release-1".into(),
        name: "Pack".into(),
        summary: None,
        files: Vec::new(),
        dependencies: BTreeMap::from([("minecraft".into(), "1.21.1".into())]),
    };
    let mut value = serde_json::to_value(index).unwrap();
    assert_eq!(value["versionId"], "release-1");
    assert!(value.get("versionNumber").is_none());
    value.as_object_mut().unwrap().remove("versionId");
    value["versionNumber"] = json!("release-1");
    assert!(serde_json::from_value::<PackIndex>(value).is_err());
}
#[test]
fn symbolic_links_and_case_collisions_are_rejected() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let path = root.join("links.zip");
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    zip.add_symlink("overrides/link", "../../external", options)
        .unwrap();
    zip.finish().unwrap();
    assert!(inspect_zip(&path).unwrap_err().contains("符号链接"));
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for name in ["overrides/Config/a.txt", "overrides/config/a.txt"] {
        zip.start_file(name, options).unwrap();
        zip.write_all(b"data").unwrap();
    }
    zip.finish().unwrap();
    assert!(inspect_zip(&path).is_err());
    cleanup(&root);
}

const MIB: usize = 1024 * 1024;

fn u0266_bytes(size: usize) -> Vec<u8> {
    (0..size).map(|index| (index * 17 % 253) as u8).collect()
}

fn local(server: &RangeServer) -> reqwest::Url {
    reqwest::Url::parse(&format!("http://{}/pack/file.jar", server.address)).unwrap()
}

fn any_response(_: &reqwest::Response) -> Result<(), String> {
    Ok(())
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

#[test]
fn u0266_a_modpack_file_resumes_its_part_and_hashes_every_byte() {
    let root = test_root();
    let bytes = u0266_bytes(2 * MIB + 7);
    let size = bytes.len() as u64;
    let sha512 = format!("{:x}", Sha512::digest(&bytes));
    let store = crate::part_store::PartStore::new(root.join("pack-cache").join(".parts"));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &sha512, size).unwrap();
    let network = crate::storage::test_client();
    let control = crate::downloads::DownloadControl::default();
    let _task = control.begin("install", "fixture", "Fixture").unwrap();
    // The first attempt is cut after 1 MiB; the second asks for the rest from the same origin.
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"p2\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"p2\"")]);
    let url = local(&server);
    let mut slot = store.open(&key, size).unwrap();
    assert!(block_on(fetch_part(&network, &url, &mut slot, size, &control, &any_response)).is_err());
    let values = block_on(fetch_part(&network, &url, &mut slot, size, &control, &any_response)).unwrap();
    assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
    assert_eq!(values, (format!("{:x}", Sha1::digest(&bytes)), sha512, size));
    assert_eq!(server.sent.load(std::sync::atomic::Ordering::SeqCst), bytes.len(), "every byte sent once");
    let cache = root.join("pack-cache").join("file.bin");
    slot.take().unwrap().publish_replace(&cache).unwrap();
    assert_eq!(fs::read(&cache).unwrap(), bytes);
    drop(control);
    cleanup(&root);
}

#[test]
fn u0266_cancelling_a_modpack_download_that_waits_for_headers_is_prompt() {
    let root = test_root();
    let cache_root = root.join("pack-cache");
    fs::create_dir_all(&cache_root).unwrap();
    let network = crate::storage::test_client();
    let observations = block_on(async {
        let mut observations = Vec::new();
        for resumable in [false, true] {
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let server = RangeServer::new(vec![Scripted::silent()]);
            let url = local(&server);
            let size = 3 * MIB as u64;
            let store = crate::part_store::PartStore::new(cache_root.join(".parts"));
            let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &"a".repeat(40), size).unwrap();
            let mut slot = if resumable { store.open(&key, size).unwrap() } else { None };
            let cache = cache_root.join("file.bin");
            let fetch = async {
                if resumable {
                    fetch_part(&network, &url, &mut slot, size, &control, &any_response).await.map(|_| ())
                } else {
                    fetch_whole(&network, &url, &cache_root, &cache, size, &control, &any_response, &|_| true).await.map(|_| ())
                }
            };
            tokio::pin!(fetch);
            let cancel = async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    while server.count() == 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                control.cancel(&task);
            };
            use futures_util::future::{select, Either};
            if let Either::Left((result, _)) = select(fetch.as_mut(), Box::pin(cancel)).await {
                panic!("the stalled request finished: {result:?}");
            }
            let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
            let prompt = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
            observations.push((resumable, prompt));
        }
        observations
    });
    // No part can exist yet while headers are awaited; the mid-body test checks leaks.
    assert_eq!(observations, [(false, true), (true, true)]);
    cleanup(&root);
}

#[test]
fn u0266_staging_a_cached_file_never_replaces_one_that_appeared() {
    let root = test_root();
    fs::create_dir_all(root.join("stage")).unwrap();
    let cache = root.join("cache.bin");
    let bytes = b"cached modpack file";
    fs::write(&cache, bytes).unwrap();
    let sizes = (format!("{:x}", Sha1::digest(bytes)), format!("{:x}", Sha512::digest(bytes)), bytes.len() as u64);
    let matches = |values: &(String, String, u64)| *values == sizes;
    let target = root.join("stage").join("mods").join("a.jar");
    let control = crate::downloads::DownloadControl::default();
    let receipt = block_on(stage_copy(&control, &cache, &target, true, &matches)).unwrap();
    assert_eq!((receipt.size, receipt.downloaded), (bytes.len() as u64, true));
    assert_eq!(fs::read(&target).unwrap(), bytes);
    fs::write(&target, b"user file").unwrap();
    let error = block_on(stage_copy(&control, &cache, &target, false, &matches)).err().unwrap();
    assert!(error.contains("已存在"), "{error}");
    assert_eq!(fs::read(&target).unwrap(), b"user file");
    let leftovers: Vec<_> = fs::read_dir(target.parent().unwrap()).unwrap().flatten().map(|entry| entry.file_name()).collect();
    assert_eq!(leftovers.len(), 1, "no stage part is left beside the target: {leftovers:?}");
    cleanup(&root);
}
#[test]
fn u0266_cancelling_a_modpack_download_mid_body_leaves_no_part_in_the_cache_and_keeps_the_resumable_one() {
    let root = test_root();
    let cache_root = root.join("pack-cache");
    fs::create_dir_all(&cache_root).unwrap();
    let bytes = u0266_bytes(3 * MIB);
    let size = bytes.len() as u64;
    let sha1 = format!("{:x}", Sha1::digest(&bytes));
    let network = crate::storage::test_client();
    let store = crate::part_store::PartStore::new(cache_root.join(".parts"));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &sha1, size).unwrap();
    let observations = block_on(async {
        let mut observations = Vec::new();
        // (resumable, cancelled: else the future is dropped, as a failing sibling does)
        for (resumable, cancels) in [(false, true), (true, true), (false, false)] {
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"p\"").stall(MIB)]);
            let url = local(&server);
            let mut slot = if resumable { store.open(&key, size).unwrap() } else { None };
            let cache = cache_root.join("file.bin");
            // Read the size from the file: a directory listing on Windows reports
            // a stale size for a file that is still open for writing.
            let written = |dir: &Path, suffix: &str| {
                fs::read_dir(dir).map(|entries| entries.flatten().filter(|entry| entry.file_name().to_string_lossy().ends_with(suffix)).map(|entry| fs::metadata(entry.path()).map_or(0, |meta| meta.len())).max().unwrap_or(0)).unwrap_or(0)
            };
            let prompt = {
            let fetch = async {
                if resumable {
                    fetch_part(&network, &url, &mut slot, size, &control, &any_response).await.map(|_| ())
                } else {
                    fetch_whole(&network, &url, &cache_root, &cache, size, &control, &any_response, &|_| true).await.map(|_| ())
                }
            };
            tokio::pin!(fetch);
            let cancel = async {
                let (dir, suffix) = if resumable { (cache_root.join(".parts"), ".part") } else { (cache_root.clone(), ".part") };
                tokio::time::timeout(Duration::from_secs(5), async {
                    while written(&dir, suffix) < MIB as u64 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                if cancels {
                    control.cancel(&task);
                }
            };
            use futures_util::future::{select, Either};
            if let Either::Left((result, _)) = select(fetch.as_mut(), Box::pin(cancel)).await {
                panic!("the stalled body finished: {result:?}");
            }
            if !cancels {
                // Dropped here, mid-body, without a cancel.
                true
            } else {
                let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
                result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")))
            }
            };
            drop(slot);
            let leaked = fs::read_dir(&cache_root).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with(".pack-download-"));
            observations.push((resumable, prompt, leaked));
        }
        observations
    });
    assert_eq!(observations, [(false, true, false), (true, true, false), (false, true, false)]);
    // The resumable attempt kept its bytes and their record for next time.
    let mut slot = store.open(&key, size).unwrap();
    assert_eq!(slot.as_ref().unwrap().done(), MIB as u64);
    slot.take().unwrap().discard();
    cleanup(&root);
}

fn pack_download<'a>(network: &'a reqwest::Client, store: &'a crate::part_store::PartStore, key: &'a crate::part_store::PartKey, root: &'a Path, cache: &'a Path, size: u64) -> PackFileDownload<'a> {
    PackFileDownload { network, parts: store, key: Some(key), cache_root: root, cache, size }
}

#[test]
fn u0266_a_modpack_file_continues_at_the_same_url_after_an_interruption_or_a_bad_part() {
    let root = test_root();
    let cache_root = root.join("pack-cache");
    fs::create_dir_all(&cache_root).unwrap();
    let bytes = u0266_bytes(3 * MIB);
    let size = bytes.len() as u64;
    let sha1 = format!("{:x}", Sha1::digest(&bytes));
    let sha512 = format!("{:x}", Sha512::digest(&bytes));
    let matches = |values: &(String, String, u64)| values.0 == sha1 && values.1 == sha512 && values.2 == size;
    let network = crate::storage::test_client();
    let store = crate::part_store::PartStore::new(cache_root.join(".parts"));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &sha512, size).unwrap();
    let cache = cache_root.join("file.bin");
    let control = crate::downloads::DownloadControl::default();
    let _task = control.begin("install", "fixture", "Fixture").unwrap();

    // (a) Cut after 1 MiB: the same URL continues with a Range request.
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
    let download = pack_download(&network, &store, &key, &cache_root, &cache, size);
    block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
    assert_eq!(server.count(), 2);
    assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
    assert_eq!(fs::read(&cache).unwrap(), bytes);
    fs::remove_file(&cache).unwrap();

    // (b) A complete part with one wrong byte: discarded, then one fetch from zero.
    let mut part = store.open(&key, size).unwrap().unwrap();
    part.restart(crate::part_store::Validator::default()).unwrap();
    let mut damaged = bytes.clone();
    damaged[7] ^= 1;
    part.append(&damaged).unwrap();
    drop(part);
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
    block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
    assert_eq!(server.count(), 1);
    assert_eq!(server.header(0, "range"), None);
    assert_eq!(fs::read(&cache).unwrap(), bytes);
    fs::remove_file(&cache).unwrap();

    // (c) A stall: one more try at the same URL continues the part.
    control.set_stall_limit(Duration::from_secs(2));
    let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
    block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
    assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
    assert_eq!(fs::read(&cache).unwrap(), bytes);
    drop(control);
    cleanup(&root);
}

struct PackFixture {
    root: PathBuf,
    cache_root: PathBuf,
    cache: PathBuf,
    bytes: Vec<u8>,
    sha512: String,
    network: reqwest::Client,
    store: crate::part_store::PartStore,
    key: crate::part_store::PartKey,
    control: crate::downloads::DownloadControl,
}

impl PackFixture {
    fn new(size: usize) -> Self {
        let root = test_root();
        let cache_root = root.join("pack-cache");
        fs::create_dir_all(&cache_root).unwrap();
        let bytes = u0266_bytes(size);
        let sha512 = format!("{:x}", Sha512::digest(&bytes));
        let store = crate::part_store::PartStore::new(cache_root.join(".parts"));
        let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &sha512, size as u64).unwrap();
        let control = crate::downloads::DownloadControl::default();
        control.begin("install", "fixture", "Fixture").unwrap();
        let cache = cache_root.join("file.bin");
        Self { root, cache_root, cache, bytes, sha512, network: crate::storage::test_client(), store, key, control }
    }

    fn run(&self, urls: &[reqwest::Url]) -> Result<(), String> {
        let download = pack_download(&self.network, &self.store, &self.key, &self.cache_root, &self.cache, self.bytes.len() as u64);
        let matches = |values: &(String, String, u64)| values.1 == self.sha512;
        block_on(download.into_cache(urls, &self.control, &any_response, &matches, None))
    }

    fn record(&self) -> Value {
        let name = format!("sha512-{}-{}.json", self.sha512, self.bytes.len());
        serde_json::from_slice(&fs::read(self.cache_root.join(".parts").join(name)).unwrap()).unwrap()
    }
}

impl Drop for PackFixture {
    fn drop(&mut self) {
        cleanup(&self.root);
    }
}

#[test]
fn u0266_a_modpack_file_gets_one_more_try_after_a_stall_without_bytes() {
    let fixture = PackFixture::new(2 * MIB);
    fixture.control.set_stall_limit(Duration::from_millis(700));
    // Headers that never come, twice in a row: one more try, not two.
    let server = RangeServer::new(vec![Scripted::silent(), Scripted::silent(), Scripted::ok(&fixture.bytes, "\"v1\"")]);
    assert_eq!(fixture.run(&[local(&server)]).unwrap_err(), crate::parts::STALLED);
    assert_eq!(server.count(), 2);
    drop(server);
    // One stall, then an answer: the second try brings the file.
    let server = RangeServer::new(vec![Scripted::silent(), Scripted::ok(&fixture.bytes, "\"v1\"")]);
    fixture.run(&[local(&server)]).unwrap();
    assert_eq!(server.count(), 2);
    assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
}

#[test]
fn u0266_a_second_modpack_url_never_throws_away_bytes_the_first_one_added() {
    let fixture = PackFixture::new(2 * MIB);
    let bytes = &fixture.bytes;
    let first = RangeServer::new(vec![Scripted::ok(bytes, "\"a\"").cut(MIB), Scripted::status(503)]);
    let second = RangeServer::new(vec![Scripted::ok(bytes, "\"b\"").cut(MIB / 2)]);
    assert!(fixture.run(&[local(&first), local(&second)]).is_err());
    assert_eq!(first.count(), 2);
    assert_eq!(first.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
    assert_eq!(second.header(0, "range"), None);
    let record = fixture.record();
    assert_eq!(record["done"], MIB as u64, "the second origin fetched in one go and left the part alone");
    assert_eq!(record["validator"]["origin"], format!("http://{}", first.address));
}

#[test]
fn a_pack_redirect_cannot_enter_a_cooling_origin() {
    let fixture = PackFixture::new(64);
    let waiting = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"w\"")]);
    crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
        .record(&format!("http://{}", waiting.address), Duration::ZERO);
    let edge = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", local(&waiting).to_string())])]);
    let other = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"o\"")]);
    fixture.run(&[local(&edge), local(&other)]).unwrap();
    assert_eq!(edge.count(), 1);
    assert_eq!(waiting.count(), 0);
    assert_eq!(other.count(), 1);
}

fn check_redirected_pack_wait(resumable: bool) {
    let fixture = PackFixture::new(64);
    let destination = RangeServer::new(vec![
        Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
        Scripted::ok(&fixture.bytes, "\"v\""),
    ]);
    let direct = local(&destination);
    let edge = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", direct.to_string())])]);
    let download = PackFileDownload {
        network: &fixture.network, parts: &fixture.store, key: resumable.then_some(&fixture.key),
        cache_root: &fixture.cache_root, cache: &fixture.cache, size: fixture.bytes.len() as u64,
    };
    let matches = |values: &(String, String, u64)| values.1 == fixture.sha512;
    let urls = [local(&edge), direct];
    let result = block_on(download.into_cache(&urls, &fixture.control, &any_response, &matches, None));
    assert_eq!(destination.count(), 1, "the direct fallback must honor the redirected 429");
    assert!(result.unwrap_err().contains("429"));
    let wait = crate::request_pacing::cooldown(&crate::sources::origin(&urls[1])).and_then(|h| h.retry_after);
    assert!(wait.is_some_and(|t| t > Duration::from_secs(50)));
    assert!(crate::request_pacing::cooldown(&crate::sources::origin(&urls[0])).is_none());
}

#[test]
fn a_pack_redirect_records_the_wait_for_a_whole_file() {
    check_redirected_pack_wait(false);
}

#[test]
fn a_pack_redirect_records_the_wait_for_a_resumable_file() {
    check_redirected_pack_wait(true);
}

#[test]
fn a_complete_modpack_part_needs_no_server_during_a_cooldown() {
    let fixture = PackFixture::new(64);
    let mut part = fixture.store.open(&fixture.key, 64).unwrap().unwrap();
    part.restart(crate::part_store::Validator::default()).unwrap();
    part.append(&fixture.bytes).unwrap();
    drop(part);
    let waiting = RangeServer::new(Vec::new());
    crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
        .record(&format!("http://{}", waiting.address), Duration::ZERO);
    fixture.run(&[local(&waiting)]).unwrap();
    assert_eq!(waiting.count(), 0);
    assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
}

#[test]
fn a_modpack_file_skips_a_server_that_asked_to_wait_and_keeps_a_new_wait() {
    // Files fetched in one go (no part), as small pack files are.
    let fixture = PackFixture::new(64);
    let run = |urls: &[reqwest::Url]| {
        let download = PackFileDownload {
            network: &fixture.network, parts: &fixture.store, key: None,
            cache_root: &fixture.cache_root, cache: &fixture.cache, size: fixture.bytes.len() as u64,
        };
        let matches = |values: &(String, String, u64)| values.1 == fixture.sha512;
        block_on(download.into_cache(urls, &fixture.control, &any_response, &matches, None))
    };

    // A server still inside a long wait is not asked; another origin is.
    let waiting = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"w\"")]);
    let other = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"o\"")]);
    crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
        .record(&format!("http://{}", waiting.address), Duration::ZERO);
    run(&[local(&waiting), local(&other)]).unwrap();
    assert_eq!(waiting.count(), 0, "the waiting server was not asked");
    assert_eq!(other.count(), 1);
    assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
    fs::remove_file(&fixture.cache).unwrap();

    // A 429 keeps the wait it asks for, and the next URL on the same
    // server is not asked during it.
    let limited = RangeServer::new(vec![
        Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
        Scripted::ok(&fixture.bytes, "\"l\""),
    ]);
    let mirror = reqwest::Url::parse(&format!("http://{}/pack/mirror.jar", limited.address)).unwrap();
    let result = run(&[local(&limited), mirror]);
    assert!(result.as_ref().unwrap_err().contains("429"), "{result:?}");
    assert_eq!(limited.count(), 1, "the second URL on the same server waits with the first");
    let wait = crate::request_pacing::cooldown(&format!("http://{}", limited.address)).and_then(|failure| failure.retry_after);
    assert!(wait.is_some_and(|wait| wait > Duration::from_secs(50)), "{wait:?}");
}

#[test]
fn u0266_a_modpack_file_stops_at_the_try_cap_even_while_each_try_adds_bytes() {
    let fixture = PackFixture::new(64);
    // Every try adds one byte, then the body breaks off: only the cap ends this.
    let mut script = vec![Scripted::ok(&fixture.bytes, "\"v1\"").cut(1)];
    script.extend((1..20).map(|from| Scripted::partial(&fixture.bytes, from, "\"v1\"").cut(1)));
    let server = RangeServer::new(script);
    assert!(fixture.run(&[local(&server)]).is_err());
    assert_eq!(server.count(), MAX_PACK_FILE_TRIES);
    assert_eq!(fixture.record()["done"], MAX_PACK_FILE_TRIES as u64);
}

#[test]
fn u0266_a_modpack_file_gives_up_on_a_url_after_its_tries() {
    let root = test_root();
    let cache_root = root.join("pack-cache");
    fs::create_dir_all(&cache_root).unwrap();
    let bytes = u0266_bytes(2 * MIB);
    let size = bytes.len() as u64;
    let sha512 = format!("{:x}", Sha512::digest(&bytes));
    let matches = |values: &(String, String, u64)| values.1 == sha512;
    let network = crate::storage::test_client();
    let store = crate::part_store::PartStore::new(cache_root.join(".parts"));
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &sha512, size).unwrap();
    let cache = cache_root.join("file.bin");
    let control = crate::downloads::DownloadControl::default();
    let _task = control.begin("install", "fixture", "Fixture").unwrap();
    // Every answer is a whole-file 200 cut early: no try continues the part.
    let server = RangeServer::new((0..6).map(|_| Scripted::ok(&bytes, "\"v1\"").cut(MIB)).collect());
    let download = pack_download(&network, &store, &key, &cache_root, &cache, size);
    let result = block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None));
    assert!(result.is_err());
    // The first try started an empty part (free); the second restarted it: not progress.
    assert_eq!(server.count(), 2);
    assert!(!cache.exists());
    drop(control);
    cleanup(&root);
}

// ---- C12: managed CurseForge modpacks ---------------------------------

struct C12Endpoints;

impl Drop for C12Endpoints {
    fn drop(&mut self) {
        crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    }
}

fn c12_endpoints(state: &LauncherState, api: &RangeServer) -> C12Endpoints {
    state
        .update(|persisted| {
            persisted.config.proxy_mode = "none".into();
            Ok(())
        })
        .unwrap();
    crate::modrinth_api::TEST_ENDPOINTS.with(|endpoints| {
        *endpoints.borrow_mut() = Some(crate::modrinth_api::TestEndpoints {
            modrinth_api: String::new(),
            curseforge_api: format!("http://{}", api.address),
            cdn: "127.0.0.1:1".parse().unwrap(),
            prepared_version: None,
        });
    });
    C12Endpoints
}

fn c12_save_key(state: &LauncherState) -> String {
    // A synthetic key of the right shape, assembled here.
    let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
    crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
    key
}

fn c12_json(value: Value) -> Scripted {
    Scripted::ok(value.to_string().as_bytes(), "\"c12\"")
}

fn c12_sha1(bytes: &[u8]) -> String {
    format!("{:x}", Sha1::digest(bytes))
}

fn c12_file(project: u64, id: u64, name: &str, bytes: &[u8], date: &str) -> Value {
    json!({
        "id": id, "modId": project, "gameId": 432, "isAvailable": true,
        "fileName": name, "fileLength": bytes.len(),
        "downloadUrl": format!("https://edge.forgecdn.net/files/{id}/{name}"),
        "hashes": [{"algo": 1, "value": c12_sha1(bytes)}],
        "gameVersions": ["1.21.1", "Fabric"], "dependencies": [],
        "fileDate": date, "releaseType": 1, "displayName": format!("Release {id}"),
    })
}

fn c12_project(id: u64, class_id: u64, name: &str, distributable: bool) -> Value {
    json!({
        "id": id, "gameId": 432, "name": name, "slug": format!("pack-{id}"),
        "summary": "", "classId": class_id, "downloadCount": 0.0, "authors": [],
        "allowModDistribution": distributable,
        "links": {"websiteUrl": format!("https://www.curseforge.com/minecraft/modpacks/pack-{id}")},
    })
}

fn c12_zip(path: &Path, name: &str, entries: Vec<Value>, overrides: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(
        &serde_json::to_vec(&json!({
            "manifestType": "minecraftModpack", "manifestVersion": 1, "name": name,
            "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.9", "primary": true}]},
            "files": entries, "overrides": "overrides",
        }))
        .unwrap(),
    )
    .unwrap();
    for (relative, bytes) in overrides {
        zip.start_file(format!("overrides/{relative}"), options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn c12_curseforge_lock_records_file_ids_and_online_source() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    let key = c12_save_key(&state);
    let cache = state.data_dir.join("pack-cache");
    fs::create_dir(&cache).unwrap();
    let first = b"first mod".as_slice();
    let second = b"second mod".as_slice();
    let optional = b"optional mod".as_slice();
    for bytes in [first, second, optional] {
        fs::write(cache.join(format!("{}.bin", c12_sha1(bytes))), bytes).unwrap();
    }
    let archive = root.join("cf.zip");
    c12_zip(
        &archive,
        "CF Fixture",
        vec![
            json!({"projectID": 101, "fileID": 201, "required": true}),
            json!({"projectID": 102, "fileID": 202, "required": true}),
            json!({"projectID": 103, "fileID": 203, "required": false}),
        ],
        &[("mods/second.jar", b"override bytes")],
    );
    let api = RangeServer::new(vec![
        c12_json(json!({"data": [
            c12_file(101, 201, "first.jar", first, "2026-01-01T00:00:00Z"),
            c12_file(102, 202, "second.jar", second, "2026-01-02T00:00:00Z"),
            c12_file(103, 203, "optional.jar", optional, "2026-01-03T00:00:00Z"),
        ]})),
        c12_json(json!({"data": [
            c12_project(101, 6, "First project", true),
            c12_project(102, 6, "Second project", true),
            c12_project(103, 6, "Optional project", true),
        ]})),
    ]);
    let _endpoints = c12_endpoints(&state, &api);
    block_on(async {
        let online_stage = root.join("online");
        fs::create_dir(&online_stage).unwrap();
        let online = curse_into(&state, &archive, &online_stage, None, true)
            .await
            .unwrap();
        assert_eq!((online.downloaded, online.skipped), (0, 0), "the cache serves both files");
        let inventory = crate::file_inventory::collect_files_controlled(&online_stage, None).unwrap();
        let origin = PackOrigin::Curseforge {
            project_id: 900,
            file_id: 9001,
            version_number: "Pack 1.0".into(),
        };
        write_import_lock(&online_stage, &online, Some(&origin), &inventory, true).unwrap();
        let lock: Value =
            serde_json::from_slice(&fs::read(online_stage.join(".launcher-pack.json")).unwrap()).unwrap();
        assert_eq!(
            lock["source"],
            json!({"kind": "curseforge", "projectId": 900, "fileId": 9001, "versionNumber": "Pack 1.0"})
        );
        let files = lock["files"].as_array().unwrap();
        assert_eq!(
            files
                .iter()
                .map(|file| (file["path"].clone(), file["projectId"].clone(), file["fileId"].clone()))
                .collect::<Vec<_>>(),
            vec![
                (json!("mods/first.jar"), json!(101), json!(201)),
                (json!("mods/optional.jar"), json!(103), json!(203)),
            ]
        );
        for (file, bytes) in files.iter().zip([first, optional]) {
            assert_eq!(file["sha1"], json!(c12_sha1(bytes)));
            assert_eq!(file["sha512"], json!(format!("{:x}", Sha512::digest(bytes))));
            assert_eq!(file["size"], json!(bytes.len()));
            assert!(file.get("sha256").is_none(), "the lock format is unchanged apart from ids");
        }
        let overrides = lock["overrides"].as_array().unwrap();
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0]["relative"], "mods/second.jar");

        let local_stage = root.join("local");
        fs::create_dir(&local_stage).unwrap();
        let local = curse_into(&state, &archive, &local_stage, None, false)
            .await
            .unwrap();
        assert_eq!((local.downloaded, local.skipped), (0, 1));
        let inventory = crate::file_inventory::collect_files_controlled(&local_stage, None).unwrap();
        write_import_lock(&local_stage, &local, None, &inventory, false).unwrap();
        let lock: Value =
            serde_json::from_slice(&fs::read(local_stage.join(".launcher-pack.json")).unwrap()).unwrap();
        assert!(lock.get("source").is_none(), "a local ZIP import is never managed");
        assert_eq!(lock["files"].as_array().unwrap().len(), 1);
        assert_eq!(lock["files"][0]["path"], "mods/first.jar");
        assert_eq!(lock["files"][0]["projectId"], 101);
        assert_eq!(lock["files"][0]["fileId"], 201);
    });
    assert_eq!(api.count(), 2, "the second resolve is answered from the cache");
    assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/files"));
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"));
    assert_eq!(api.header(0, "x-api-key").as_deref(), Some(key.as_str()));
    assert_eq!(api.header(1, "x-api-key").as_deref(), Some(key.as_str()));
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_a_restricted_file_stops_the_install_before_any_download() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    c12_save_key(&state);
    let bytes = b"restricted bytes".as_slice();
    // A file the launcher may download, in no cache: fetching it first
    // would fail against the closed CDN instead of listing the others.
    let mut free = c12_file(300, 400, "free.jar", b"free bytes", "2026-01-01T00:00:00Z");
    free["downloadUrl"] = json!("https://edge.forgecdn.net/files/400/free.jar");
    let mut null_url = c12_file(301, 401, "null.jar", bytes, "2026-01-01T00:00:00Z");
    null_url["downloadUrl"] = Value::Null;
    let author = c12_file(302, 402, "author.jar", bytes, "2026-01-01T00:00:00Z");
    let mut off_cdn = c12_file(303, 403, "offcdn.jar", bytes, "2026-01-01T00:00:00Z");
    off_cdn["downloadUrl"] = json!("https://example.com/files/offcdn.jar");
    let mut optional = c12_file(304, 404, "optional.jar", bytes, "2026-01-01T00:00:00Z");
    optional["downloadUrl"] = Value::Null;
    let api = RangeServer::new(vec![
        c12_json(json!({"data": [free, null_url, author, off_cdn, optional]})),
        c12_json(json!({"data": [
            c12_project(300, 6, "Free project", true),
            c12_project(301, 6, "Restricted null", true),
            c12_project(302, 6, "Restricted author", false),
            c12_project(303, 6, "Restricted cdn", true),
            c12_project(304, 6, "Unselected optional", true),
        ]})),
    ]);
    let _endpoints = c12_endpoints(&state, &api);
    let archive = root.join("pack.zip");
    c12_zip(
        &archive,
        "Restricted pack",
        vec![
            json!({"projectID": 300, "fileID": 400, "required": true}),
            json!({"projectID": 301, "fileID": 401, "required": true}),
            json!({"projectID": 302, "fileID": 402, "required": true}),
            json!({"projectID": 303, "fileID": 403, "required": true}),
            json!({"projectID": 304, "fileID": 404, "required": false}),
        ],
        &[],
    );
    let stage = root.join("stage");
    fs::create_dir(&stage).unwrap();
    let error = block_on(curse_into(&state, &archive, &stage, None, false))
        .err()
        .expect("a restricted selected file must stop the install");
    assert_eq!(api.count(), 2, "one files batch and one projects batch, then nothing");
    let files = error.strip_prefix(MANUAL_DOWNLOAD).unwrap_or_else(|| panic!("{error}"));
    let listed = files.split('；').collect::<Vec<_>>();
    assert_eq!(listed.len(), 3, "every restricted selected file, and only those: {files}");
    for (name, path) in [
        ("Restricted null", "mods/null.jar"),
        ("Restricted author", "mods/author.jar"),
        ("Restricted cdn", "mods/offcdn.jar"),
    ] {
        assert!(
            listed.iter().any(|entry| entry.starts_with(&format!("「{name}」 → {path}（https://www.curseforge.com/"))),
            "{name}: {files}"
        );
    }
    assert!(fs::read_dir(&stage).unwrap().next().is_none(), "nothing is downloaded or staged");
    assert!(
        !state.data_dir.join("pack-cache").exists()
            || fs::read_dir(state.data_dir.join("pack-cache")).unwrap().next().is_none(),
        "nothing reached the cache"
    );
    let app_error = crate::errors::expected(error.clone());
    assert_eq!(app_error.code, "modpack.manualDownload");
    assert_eq!(app_error.params["files"].as_str(), Some(files));
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_curseforge_failures_in_modpack_flows_reach_the_ui_as_platform_codes() {
    use crate::{
        curseforge_api::CF_HTTP_FAILED,
        errors::curseforge::{CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND},
    };
    let http = format!("{CF_HTTP_FAILED}500）");
    for error in [CF_UNREACHABLE, CF_READ_FAILED, CF_REFUSED, CF_RATE_LIMITED, http.as_str()] {
        assert_eq!(crate::errors::expected(cf_platform(error.to_owned())).code, "modpack.platformUnavailable", "{error}");
    }
    assert_eq!(crate::errors::expected(cf_platform(NOT_FOUND.to_owned())).code, "discover.projectNotFound");
    for kept in ["所选项目不是整合包", MANUAL_DOWNLOAD, NOT_RELEASE] {
        assert_eq!(cf_platform(kept.to_owned()), kept, "other texts pass through");
    }
    // Through the pack-file lookup: a refused project, then a file CurseForge does not have.
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    c12_save_key(&state);
    let bytes = b"mapped bytes".as_slice();
    let api = RangeServer::new(vec![
        Scripted::status(403),
        c12_json(json!({"data": c12_project(900, 4471, "Pack", true)})),
        Scripted::status(404),
        Scripted::status(404),
        Scripted::status(403),
        // The list: a refused files page, then a refused lookup of the installed file.
        c12_json(json!({"data": c12_project(902, 4471, "Pack 902", true)})),
        Scripted::status(403),
        c12_json(json!({"data": c12_project(903, 4471, "Pack 903", true)})),
        c12_json(json!({"data": [c12_file(903, 9031, "release-9031.zip", bytes, "2026-01-01T00:00:00Z")]})),
        Scripted::status(401),
        // A manifest whose file, then whose project, CurseForge does not return.
        c12_json(json!({"data": []})),
        c12_json(json!({"data": [c12_file(1, 4, "gone.jar", bytes, "2026-01-01T00:00:00Z")]})),
        c12_json(json!({"data": []})),
    ]);
    let _endpoints = c12_endpoints(&state, &api);
    // One file each: the answers are cached by request, so every case asks its own.
    let manifest_of = |file: u64| -> CurseManifest {
        serde_json::from_value(json!({
            "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Pack",
            "minecraft": {"version": "1.21.1", "modLoaders": []},
            "files": [{"projectID": 1, "fileID": file, "required": true}], "overrides": "overrides",
        }))
        .unwrap()
    };
    block_on(async {
        let session = crate::curseforge_packs::CfSession::new(&state, None).unwrap();
        let refused = curseforge_pack_file(&state, &session, 900, 9001).await.err().unwrap();
        assert_eq!(crate::errors::expected(refused).code, "modpack.platformUnavailable");
        let missing = curseforge_pack_file(&state, &session, 900, 9002).await.err().unwrap();
        assert_eq!(crate::errors::expected(missing).code, "discover.projectNotFound");
        let gone = curseforge_pack_versions(&state, 901, None).await.err().unwrap();
        assert_eq!(crate::errors::expected(gone).code, "discover.projectNotFound");
        let refused = resolve_manifest(&state, &session, &manifest_of(2), false).await.err().unwrap();
        assert_eq!(crate::errors::expected(refused).code, "modpack.platformUnavailable");
        let page = curseforge_pack_versions(&state, 902, None).await.err().unwrap();
        assert_eq!(crate::errors::expected(page).code, "modpack.platformUnavailable", "a refused files page");
        let installed = curseforge_pack_versions(&state, 903, Some(9030)).await.err().unwrap();
        assert!(installed.contains("401/403"), "a 401 is not reported as a 403: {installed}");
        assert_eq!(crate::errors::expected(installed).code, "modpack.platformUnavailable", "a refused installed-file lookup");
        for (file, expected) in [(3, MANIFEST_FILE_MISSING), (4, MANIFEST_PROJECT_MISSING)] {
            let error = resolve_manifest(&state, &session, &manifest_of(file), false).await.err().unwrap();
            assert_eq!(error, expected);
            assert_eq!(crate::errors::expected(error).code, "modpack.manifestMissing");
        }
    });
    assert_eq!(api.count(), 13);
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_the_online_pack_file_must_be_a_release_modpack_zip() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    c12_save_key(&state);
    let bytes = b"pack zip bytes".as_slice();
    let mut replies = vec![c12_json(json!({"data": c12_project(410, 6, "Not a pack", true)}))];
    replies.push(c12_json(json!({"data": c12_project(411, 4471, "Beta pack", true)})));
    let mut beta = c12_file(411, 4111, "pack.zip", bytes, "2026-01-01T00:00:00Z");
    beta["releaseType"] = json!(2);
    replies.push(c12_json(json!({"data": beta})));
    replies.push(c12_json(json!({"data": c12_project(412, 4471, "Server pack", true)})));
    let mut server = c12_file(412, 4121, "pack.zip", bytes, "2026-01-01T00:00:00Z");
    server["isServerPack"] = json!(true);
    replies.push(c12_json(json!({"data": server})));
    replies.push(c12_json(json!({"data": c12_project(413, 4471, "Not zip", true)})));
    replies.push(c12_json(json!({"data": c12_file(413, 4131, "pack.tar", bytes, "2026-01-01T00:00:00Z")})));
    replies.push(c12_json(json!({"data": c12_project(414, 4471, "No sha1", true)})));
    let mut no_sha1 = c12_file(414, 4141, "pack.zip", bytes, "2026-01-01T00:00:00Z");
    no_sha1["hashes"] = json!([]);
    replies.push(c12_json(json!({"data": no_sha1})));
    replies.push(c12_json(json!({"data": c12_project(415, 4471, "Restricted project", false)})));
    replies.push(c12_json(json!({"data": c12_file(415, 4151, "pack.zip", bytes, "2026-01-01T00:00:00Z")})));
    replies.push(c12_json(json!({"data": c12_project(416, 4471, "No url", true)})));
    let mut no_url = c12_file(416, 4161, "pack.zip", bytes, "2026-01-01T00:00:00Z");
    no_url["downloadUrl"] = Value::Null;
    replies.push(c12_json(json!({"data": no_url})));
    let mut project = c12_project(900, 4471, "Good pack", true);
    let icon = "https://media.forgecdn.net/avatars/100/200/fixture.png";
    project["logo"] = json!({"url": icon});
    replies.push(c12_json(json!({"data": project})));
    let mut good = c12_file(900, 9001, "pack.zip", bytes, "2026-01-01T00:00:00Z");
    good["displayName"] = json!("Pack 1.2.0");
    replies.push(c12_json(json!({"data": good})));
    let api = RangeServer::new(replies);
    let _endpoints = c12_endpoints(&state, &api);
    block_on(async {
        let session = crate::curseforge_packs::CfSession::new(&state, None).unwrap();
        let refused = |before: usize, error: String, expected: &str, calls: usize| {
            assert!(error.contains(expected), "{error}");
            assert_eq!(api.count() - before, calls, "{expected}");
        };
        let before = api.count();
        let error = curseforge_pack_file(&state, &session, 410, 4101)
            .await
            .err()
            .expect("a class-6 project is not a modpack");
        refused(before, error, "所选项目不是整合包", 1);
        for (project, file, expected) in [
            (411, 4111, NOT_RELEASE),
            (412, 4121, NOT_RELEASE),
            (413, 4131, ".zip"),
            (414, 4141, "SHA-1"),
            (415, 4151, MANUAL_DOWNLOAD),
            (416, 4161, MANUAL_DOWNLOAD),
        ] {
            let before = api.count();
            let error = curseforge_pack_file(&state, &session, project, file)
                .await
                .err()
                .expect("this pack file must be refused");
            refused(before, error, expected, 2);
        }
        let before = api.count();
        let (project, file, url) = curseforge_pack_file(&state, &session, 900, 9001).await.unwrap();
        assert_eq!(api.count() - before, 2);
        assert_eq!((project.id, project.name.as_str()), (900, "Good pack"));
        assert_eq!(project.icon_url.as_deref(), Some(icon));
        assert!(project_icon_request(&state, project.icon_url.as_deref()).is_some());
        assert!(file.release);
        assert_eq!(file.label, "Pack 1.2.0");
        assert_eq!(url, format!("https://edge.forgecdn.net/files/9001/pack.zip"));
        assert_eq!(
            (file.sha1.as_deref(), file.size),
            (Some(c12_sha1(bytes).as_str()), bytes.len() as u64)
        );
    });
    if crate::curseforge_key::builtin_cf_key().is_none() {
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", "").unwrap();
        let error = crate::curseforge_packs::CfSession::new(&state, None)
            .err()
            .expect("no key must refuse the session");
        assert_eq!(error, "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。");
        assert_eq!(api.count(), 15, "no request is made without a key");
    }
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_only_newer_releases_are_listed() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    c12_save_key(&state);
    let bytes = b"release bytes".as_slice();
    let page = |_project: u64, files: Vec<Value>| c12_json(json!({"data": files}));
    let newer = c12_file(500, 510, "release-510.zip", bytes, "2026-02-05T00:00:00Z");
    let mut beta = c12_file(500, 511, "beta-511.zip", bytes, "2026-02-06T00:00:00Z");
    beta["releaseType"] = json!(2);
    let mut alpha = c12_file(500, 512, "alpha-512.zip", bytes, "2026-02-07T00:00:00Z");
    alpha["releaseType"] = json!(3);
    let mut server = c12_file(500, 513, "server-513.zip", bytes, "2026-02-08T00:00:00Z");
    server["isServerPack"] = json!(true);
    let installed = c12_file(500, 509, "release-509.zip", bytes, "2026-02-01T00:00:00Z");
    let older = c12_file(500, 508, "release-508.zip", bytes, "2026-01-01T00:00:00Z");
    let api = RangeServer::new(vec![
        // A page holding the installed file stops the scan.
        c12_json(json!({"data": c12_project(500, 4471, "Pack 500", true)})),
        page(500, vec![newer, beta, alpha, server, installed, older]),
        // The installed file is gone: every release counts.
        c12_json(json!({"data": c12_project(501, 4471, "Pack 501", true)})),
        page(
            501,
            vec![
                c12_file(501, 521, "release-521.zip", bytes, "2026-03-02T00:00:00Z"),
                c12_file(501, 520, "release-520.zip", bytes, "2026-03-01T00:00:00Z"),
            ],
        ),
        Scripted::status(404),
        // No installed version: every release the install would accept.
        c12_json(json!({"data": c12_project(502, 4471, "Pack 502", true)})),
        page(
            502,
            vec![
                c12_file(502, 531, "release-531.zip", bytes, "2026-04-02T00:00:00Z"),
                {
                    let mut beta = c12_file(502, 532, "beta-532.zip", bytes, "2026-04-03T00:00:00Z");
                    beta["releaseType"] = json!(2);
                    beta
                },
                {
                    let mut no_sha1 = c12_file(502, 533, "release-533.zip", bytes, "2026-04-04T00:00:00Z");
                    no_sha1["hashes"] = json!([]);
                    no_sha1
                },
                c12_file(502, 534, "release-534.tar", bytes, "2026-04-05T00:00:00Z"),
                {
                    let mut empty = c12_file(502, 535, "release-535.zip", bytes, "2026-04-06T00:00:00Z");
                    empty["fileLength"] = json!(0);
                    empty
                },
                {
                    let mut long = c12_file(502, 536, "release-536.zip", bytes, "2026-04-07T00:00:00Z");
                    long["displayName"] = json!("x".repeat(257));
                    long
                },
                c12_file(502, 537, "RELEASE-537.ZIP", bytes, "2026-04-08T00:00:00Z"),
                {
                    let mut named = c12_file(502, 538, "release-538.zip", bytes, "2026-04-09T00:00:00Z");
                    named["displayName"] = json!("y".repeat(256));
                    named
                },
                {
                    let mut huge = c12_file(502, 539, "release-539.zip", bytes, "2026-04-10T00:00:00Z");
                    huge["fileLength"] = json!(MAX_ARCHIVE_BYTES + 1);
                    huge
                },
                {
                    let mut largest = c12_file(502, 540, "release-540.zip", bytes, "2026-04-11T00:00:00Z");
                    largest["fileLength"] = json!(MAX_ARCHIVE_BYTES);
                    largest
                },
            ],
        ),
    ]);
    let _endpoints = c12_endpoints(&state, &api);
    block_on(async {
        let (newer, missing) = curseforge_pack_versions(&state, 500, Some(509)).await.unwrap();
        assert!(!missing);
        assert_eq!(newer.len(), 1, "{:?}", newer.iter().map(|version| &version.id).collect::<Vec<_>>());
        assert_eq!(newer[0].id, "510");
        assert_eq!(newer[0].name, "Release 510");
        assert_eq!(newer[0].version_number, "Release 510");
        assert_eq!(newer[0].game_versions, ["1.21.1"]);
        assert_eq!(newer[0].loaders, ["fabric"]);
        assert_eq!(newer[0].date_published, "2026-02-05T00:00:00Z");
        assert_eq!(newer[0].size, bytes.len() as u64);

        let (all, missing) = curseforge_pack_versions(&state, 501, Some(599)).await.unwrap();
        assert!(missing, "a 404 on the installed file means it is gone");
        assert_eq!(all.iter().map(|version| version.id.as_str()).collect::<Vec<_>>(), ["521", "520"]);

        let (all, missing) = curseforge_pack_versions(&state, 502, None).await.unwrap();
        assert!(!missing);
        assert_eq!(
            all.iter().map(|version| version.id.as_str()).collect::<Vec<_>>(),
            ["540", "538", "537", "531"],
            "no beta and nothing the install refuses (no SHA-1, not .zip, empty, over 2 GiB, a name over 256 bytes); \
                 a .ZIP, a 256-byte name and exactly 2 GiB are accepted"
        );
    });
    assert_eq!(api.count(), 7);
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_the_version_list_reads_pages_until_the_installed_file() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let (state, _) = shared_export_fixture(&root);
    let state = Arc::new(state);
    c12_save_key(&state);
    let bytes = b"paged bytes".as_slice();
    let release = |id: u64| {
        let minutes = id - 6990;
        let date = format!("2026-05-01T{:02}:{:02}:00Z", minutes / 60, minutes % 60);
        c12_file(600, id, &format!("release-{id}.zip"), bytes, &date)
    };
    // Page one: 50 newer releases in no particular order. Page two, also
    // full: 48 newer ones, the installed file and an older one.
    let first = (0..50u64).map(|n| release(7048 + (n * 37) % 50)).collect::<Vec<_>>();
    let mut second = (7000..7048u64).map(release).collect::<Vec<_>>();
    second.push(release(6999));
    second.push(release(6998));
    let api = RangeServer::new(vec![
        c12_json(json!({"data": c12_project(600, 4471, "Pack 600", true)})),
        c12_json(json!({"data": first})),
        c12_json(json!({"data": second})),
        c12_json(json!({"data": [release(6990)]})),
    ]);
    let _endpoints = c12_endpoints(&state, &api);
    let (newer, missing) = block_on(curseforge_pack_versions(&state, 600, Some(6999))).unwrap();
    assert!(!missing);
    let expected = (7000..7098u64).rev().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(newer.iter().map(|version| version.id.clone()).collect::<Vec<_>>(), expected, "newest first, none older");
    assert_eq!(api.count(), 3, "the page holding the installed file is the last one read");
    assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/600/files?pageSize=50&index=0"));
    assert_eq!(api.header(2, ":path").as_deref(), Some("/mods/600/files?pageSize=50&index=50"));
    drop(state);
    cleanup(&root);
}

#[test]
fn c12_origin_matches_only_its_own_manifest() {
    let modrinth = PackOrigin::Modrinth {
        project_id: "pack".into(),
        version_id: "v1".into(),
        version_number: "1.0".into(),
    };
    let curseforge = PackOrigin::Curseforge {
        project_id: 1,
        file_id: 2,
        version_number: "1.0".into(),
    };
    assert!(modrinth.matches_archive(true, false));
    assert!(!modrinth.matches_archive(false, true));
    assert!(modrinth.matches_archive(true, true), "a Modrinth index wins when both exist");
    assert!(curseforge.matches_archive(false, true));
    assert!(!curseforge.matches_archive(true, true), "a Modrinth index wins when both exist");
    assert!(!curseforge.matches_archive(true, false));
    assert!(!curseforge.matches_archive(false, false));
}

#[test]
fn c12_curseforge_install_orders_its_guards_and_wraps_requests() {
    let source = crate::storage::executable_source(concat!(
        include_str!("../modpacks.rs"),
        include_str!("../curseforge_pack.rs"),
        include_str!("../pack_versions.rs"),
    ));
    let body = |name: &str| {
        let (_, rest) = source.split_once(name).unwrap();
        rest.split_once("\n}").unwrap().0.to_owned()
    };
    let command = body("pub async fn install_curseforge_modpack(");
    let lock = command.find("state.operation.lock().await").unwrap();
    let project = command.find("crate::resource_request::project_id(&project_id)?").unwrap();
    let range = command.find("if file_id == 0 || file_id > u32::MAX as u64").unwrap();
    assert!(project < lock && range < lock);
    assert!(lock < command.find("begin_recorded(").unwrap());
    let body_call = command.find("install_curseforge_modpack_body(").unwrap();
    assert!(command.find("begin_recorded(").unwrap() < body_call);
    let forget = "forget_retry_when_kept(&state, &task, &result);";
    assert!(body_call < command.find(forget).unwrap());
    assert!(command.find(forget).unwrap() < command.find(".finish_with_result(&task,").unwrap());
    assert!(command.contains("request_ledger"), "the CurseForge install is guarded");
    assert!(command.find("drop(_operation)").unwrap() < command.find("spawn_project_icon(").unwrap());
    assert!(command.contains("result.map_err(crate::errors::expected)"));
    let queued = body("pub(crate) async fn run_queued_curseforge_modpack(");
    let run = queued.find(".run_queued(&state.operation, &task,").unwrap();
    assert!(run < queued.find("install_curseforge_modpack_body(").unwrap());
    assert!(queued.find("install_curseforge_modpack_body(").unwrap() < queued.find(forget).unwrap());
    let shared = body("async fn install_curseforge_modpack_body(");
    let guard = shared
        .find("crate::instance_guards::require_install_root_stopped(&state, &state.snapshot()?.config)?;")
        .unwrap();
    let project = shared.find("crate::resource_request::project_id(project_id)?").unwrap();
    let range = shared.find("if file_id == 0 || file_id > u32::MAX as u64").unwrap();
    assert!(project < guard && range < guard, "the journal's ids are checked before the guard");
    let session = shared.find("crate::curseforge_packs::CfSession::new(state, None)?").unwrap();
    assert!(guard < session);
    assert!(session < shared.find("curseforge_pack_file(").unwrap());
    let sweep = shared.find("sweep_pack_downloads(&directory,").unwrap();
    let remove = shared.find("let _downloaded = RemoveOnDrop(archive.clone());").unwrap();
    let fetch = shared.find("fetch_verified(").unwrap();
    let import = shared.find("import_inner(").unwrap();
    assert!(sweep < remove && remove < fetch && fetch < import);
    let pack_file = body("async fn curseforge_pack_file(");
    for call in ["crate::curseforge_packs::pack_project(", "crate::curseforge_packs::pack_file("] {
        let at = pack_file.find(call).unwrap();
        assert!(
            pack_file[..at].ends_with("crate::curseforge_api::in_task(state, "),
            "{call} must be raced against its task's cancel"
        );
    }
    let versions = body("async fn curseforge_pack_versions(");
    assert!(!versions.contains("in_task("), "the update check is not a task");
    let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat(&shared[import..]).contains(
            "Some(PackOrigin::Curseforge { project_id, file_id, version_number: file.label, }),"
        ),
        "the online install records its source: the checked ids and the file's label"
    );
    let list = flat(&body("pub async fn list_curseforge_modpack_versions("));
    assert!(list.contains("let project_id = crate::resource_request::project_id(&project_id)?;"));
    assert!(list.contains("Ok(curseforge_pack_versions(&state, project_id, None).await?.0)"), "the install list has no installed file");
}

#[test]
fn u0256_a_modpack_failure_that_kept_files_is_not_offered_again() {
    let root = test_root();
    let state = LauncherState::test_fixture(root.join("profile"), Default::default(), crate::storage::test_client());
    let request = crate::downloads::RetryRequest::ModrinthModpack {
        project_id: "pack".into(),
        modpack_version_id: "v1".into(),
        name: None,
        include_optional: false,
    };
    let cases = [
        (format!("{PACK_STAGE_KEPT} C:\\stage：denied"), false),
        (format!("{PACK_FILES_KEPT} C:\\pack，登记失败：busy"), false),
        ("整合包文件下载失败（HTTP 503）".to_owned(), true),
    ];
    for (error, retryable) in cases {
        let task = state.control.begin_recorded("modpack", "pack", "安装 Modrinth 整合包", None, request.clone()).unwrap();
        let result: Result<(), String> = Err(error.clone());
        forget_retry_when_kept(&state, &task, &result);
        state.control.finish(&task, Some(&error));
        let row = state.control.list().into_iter().find(|job| job.id == task).unwrap();
        assert_eq!(row.retryable, retryable, "{error}");
    }
    // The real messages start with these constants.
    let source = crate::storage::executable_source(include_str!("../modpacks.rs"));
    assert!(source.contains("format!(\"{PACK_STAGE_KEPT} {}：{error}\", kept.display())"));
    assert!(source.contains("format!(\"{PACK_FILES_KEPT} {}，登记失败：{e}\", final_dir.display())"));
    drop(state);
    cleanup(&root);
}

#[test]
fn install_modrinth_modpack_duplicate_request_creates_one_job() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let state = Arc::new(LauncherState::test_fixture(
        root.join("profile"),
        Default::default(),
        crate::storage::test_client(),
    ));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let gate = Arc::new(tokio::sync::Notify::new());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let first = {
            let state = state.clone();
            let calls = calls.clone();
            let gate = gate.clone();
            async move {
                run_modrinth_modpack_command(
                    &state,
                    Some("request-1"),
                    "project".into(),
                    "version".into(),
                    None,
                    false,
                    async move {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let _ = started_tx.send(());
                        gate.notified().await;
                        Ok(PackImportResult {
                            icon_url: None,
                            lock_sha256: None,
                            instance: Instance { id: "pack-instance".into(), ..Default::default() },
                            downloaded: 1,
                            skipped_optional: 0,
                            warnings: Vec::new(),
                        })
                    },
                    |_| {},
                )
                .await
            }
        };
        let second = {
            let state = state.clone();
            let calls = calls.clone();
            async move {
                run_modrinth_modpack_command(
                    &state,
                    Some("request-1"),
                    "project".into(),
                    "version".into(),
                    None,
                    false,
                    async move {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(PackImportResult {
                            icon_url: None,
                            lock_sha256: None,
                            instance: Instance { id: "pack-instance".into(), ..Default::default() },
                            downloaded: 2,
                            skipped_optional: 0,
                            warnings: Vec::new(),
                        })
                    },
                    |_| {},
                )
                .await
            }
        };
        let release = async {
            started_rx.await.unwrap();
            gate.notify_one();
        };
        let (first, second, ()) = futures_util::future::join3(first, second, release).await;
        let first = first.expect("the first install succeeds");
        let second = second.expect("the duplicate returns the first result");
        assert_eq!(second.downloaded, first.downloaded, "the duplicate gets the stored result");
        let third = run_modrinth_modpack_command(
            &state,
            Some("request-1"),
            "project".into(),
            "version".into(),
            None,
            false,
            async {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(PackImportResult {
                    icon_url: None,
                    lock_sha256: None,
                    instance: Instance { id: "pack-instance".into(), ..Default::default() },
                    downloaded: 3,
                    skipped_optional: 0,
                    warnings: Vec::new(),
                })
            },
            |_| {},
        )
        .await
        .expect("the finished result is returned");
        assert_eq!(third.downloaded, first.downloaded);
        let jobs = state
            .control
            .list()
            .into_iter()
            .filter(|job| job.kind == "modpack")
            .count();
        assert_eq!(jobs, 1, "a duplicate request must not create a second job");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "the install body runs once");
    });
    drop(state);
    cleanup(&root);
}

#[test]
fn a_second_import_of_the_same_name_gets_a_folder_suffix() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions/Pack")).unwrap();
    let config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted { config: config.clone(), ..Default::default() },
        crate::storage::test_client(),
    );
    assert_eq!(
        import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(),
        "Pack-2",
        "the check looks in <root>/versions, not versions/versions"
    );
    std::fs::create_dir_all(root.join("versions/Pack-2")).unwrap();
    assert_eq!(
        import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(),
        "Pack-3"
    );
}

#[test]
fn c36_startup_sweeps_only_abandoned_one_shot_pack_files() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let cache = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache).unwrap();
    let part = || cache.join(format!(".pack-download-{}.part", uuid::Uuid::new_v4()));
    let abandoned = part();
    let active = part();
    let unrelated = cache.join(".pack-download-not-a-uuid.part");
    let verified = cache.join("pack.bin");
    for path in [&abandoned, &active, &unrelated, &verified] {
        fs::write(path, b"pack").unwrap();
        crate::staging::make_directory_old(path);
    }
    let downloading = part();
    let writer = crate::download_io::DownloadPart::create_locked(downloading.clone()).unwrap();
    crate::staging::make_directory_old(&downloading);
    let lock = fs::OpenOptions::new().write(true).open(&active).unwrap();
    lock.lock().unwrap();
    cleanup_stale_pack_staging(&state);
    assert!(!abandoned.exists());
    assert!(active.exists() && unrelated.exists() && verified.exists());
    drop(lock);
    cleanup_stale_pack_staging(&state);
    assert!(downloading.exists());
    drop(writer);
    assert!(!active.exists());
}

#[test]
fn c07_an_import_passes_over_the_path_of_a_parked_restore() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions")).unwrap();
    let config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    let parked = Instance {
        id: "parked".into(),
        name: "Pack".into(),
        version_id: "Pack".into(),
        kind: "version".into(),
        game_folder: config.game_directory.clone(),
        game_directory: root.join("versions/Pack").to_string_lossy().into_owned(),
        isolated: true,
        ..Instance::default()
    };
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted {
            config: config.clone(),
            instances: vec![parked.clone()],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    // A restore of versions/Pack stopped with the folder parked elsewhere.
    let folder = state.data_dir.join("instance-backups/parked");
    std::fs::create_dir_all(&folder).unwrap();
    let identity = serde_json::json!({ "id": uuid::Uuid::new_v4(), "manifestSha256": "0" });
    let intent = serde_json::json!({
        "token": uuid::Uuid::new_v4(),
        "kind": "backup",
        "before": parked,
        "after": parked,
        "original": identity,
        "selected": identity,
    });
    std::fs::write(folder.join("restore-in-progress.json"), intent.to_string()).unwrap();
    assert_eq!(import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(), "Pack-2");
}

#[test]
fn n9_imports_refuse_an_official_version_folder_name() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions")).unwrap();
    let config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted { config: config.clone(), ..Default::default() },
        crate::storage::test_client(),
    );
    cache_official_import_name(&state);
    let error = import_folder_name(&state, &config, &root, "1.19.4", "1.21.1").unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.officialVersionName");
}

fn cache_official_import_name(state: &LauncherState) {
    let manifest = serde_json::json!({
        "latest": { "release": "1.19.4", "snapshot": "1.19.4" },
        "versions": [{
            "id": "1.19.4", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/a/1.19.4.json",
            "sha1": "a".repeat(40)
        }]
    });
    std::fs::write(state.data_dir.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
}

#[test]
fn a_conversion_directory_error_does_not_exhaust_import_names() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let root = Path::new(&config.game_directory);
    fs::write(state.data_dir.join("instance-conversions"), b"not a directory").unwrap();

    // Only the requested name is official. Trying a suffix or UUID would bypass this check.
    cache_official_import_name(&state);
    let error = import_folder_name(&state, &config, root, "1.19.4", "1.21.1").unwrap_err();
    assert_eq!(error, crate::errors::INSTANCE_OFFICIAL_NAME);

    let error = crate::instance_guards::require_version_available(&state, root, "Pack").unwrap_err();
    assert_eq!(import_folder_name(&state, &config, root, "Pack", "1.21.1").unwrap_err(), error);
}

#[test]
fn n2_a_bootstrap_during_an_import_never_deletes_its_stage() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions")).unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = std::sync::Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ));
    let mut running = pack_staging_directory(&root).unwrap();
    let running_path = running.path().to_path_buf();
    std::fs::create_dir_all(running.path().join("mods")).unwrap();
    std::fs::write(running.path().join("mods/a.jar"), b"still importing").unwrap();
    running.preserve();

    // An import owns the operation lock while bootstrap is called by a
    // reload. The sweep must skip, not delete the live staging directory.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    {
        let _import = state.operation.try_lock().unwrap();
        runtime.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
    }
    assert!(running_path.join("mods/a.jar").is_file(), "the running import keeps its files");

    // The sweep is once per process: a later reload must not delete a new
    // import either, and must not run the missed sweep retrospectively.
    let mut later = pack_staging_directory(&root).unwrap();
    let later_path = later.path().to_path_buf();
    later.preserve();
    runtime.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
    assert!(later_path.is_dir(), "a second bootstrap does not sweep again");

    // A different process (fresh state) still cleans a leftover stage.
    let mut leftover = pack_staging_directory(&root).unwrap();
    let leftover_path = leftover.path().to_path_buf();
    leftover.preserve();
    drop(leftover);
    let fresh = LauncherState::test_fixture(
        holder.path().join("data2"),
        crate::models::Persisted {
            config: state.snapshot().unwrap().config,
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    cleanup_stale_pack_staging_at_startup(&fresh);
    assert!(!leftover_path.exists(), "the startup sweep removes abandoned stages");
    assert_eq!(std::fs::read(running_path.join("mods/a.jar")).unwrap(), b"still importing");
    assert!(later_path.is_dir(), "another profile cannot sweep a live stage");

    // L5: the sweep deletes folders, so it runs on the blocking pool and
    // never on the async thread that drives bootstrap.
    let driver = std::thread::current().id();
    let single = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    single.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
    let swept_on: Vec<_> = SWEEP_THREADS
        .lock()
        .unwrap()
        .iter()
        .filter(|(directory, _)| *directory == state.data_dir)
        .map(|(_, thread)| *thread)
        .collect();
    assert_eq!(swept_on.len(), 3, "one sweep call per bootstrap");
    assert!(swept_on.iter().all(|thread| *thread != driver), "never on the async driver thread");
}

#[test]
fn copy_sweep_requires_the_lock_or_an_old_unlocked_legacy_name() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let parent = holder.path().join("game").join(PACK_STAGING_DIRECTORY);
    let path = || parent.join(format!(".copy-{}", uuid::Uuid::new_v4()));
    let mut running = crate::staging::StagingDirectory::create_locked(path()).unwrap();
    let live = running.path().to_owned();
    let old = path();
    let fresh = path();
    let other = parent.join(".copy-user");
    for dir in [&old, &fresh, &other] {
        fs::create_dir(dir).unwrap();
    }
    for dir in [&live, &old, &other] {
        crate::staging::make_directory_old(dir);
    }
    cleanup_stale_pack_staging(&state);
    assert!(live.is_dir() && fresh.is_dir() && other.is_dir());
    assert!(!old.exists());
    running.preserve();
    drop(running);
    cleanup_stale_pack_staging(&state);
    assert!(!live.exists() && !live.with_extension("lock").exists());
}

#[test]
fn pack_staging_lives_outside_versions_and_is_cleaned_at_startup() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("versions/Pack")).unwrap();
    let mut stage = pack_staging_directory(&root).unwrap();
    let staged = stage.path().to_path_buf();
    assert!(
        staged.starts_with(root.join(PACK_STAGING_DIRECTORY)),
        "{}",
        staged.display()
    );
    assert!(!staged.starts_with(root.join("versions")), "never inside versions/");
    stage.preserve();
    drop(stage);
    let keep = root.join(PACK_STAGING_DIRECTORY).join("notes.txt");
    std::fs::write(&keep, b"not ours").unwrap();
    let restore = root.join(PACK_STAGING_DIRECTORY).join(".restore-active");
    let previous = root.join(PACK_STAGING_DIRECTORY).join(".before-restore-active");
    std::fs::create_dir_all(&restore).unwrap();
    std::fs::create_dir_all(&previous).unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    cleanup_stale_pack_staging(&state);
    assert!(!staged.exists(), "an interrupted import leaves no stage");
    assert!(keep.is_file(), "a file we do not own is kept");
    assert!(restore.is_dir() && previous.is_dir(), "restore staging is durable, not disposable");
    assert!(root.join("versions/Pack").is_dir());
}

#[test]
fn l3_a_stage_that_could_not_be_published_survives_the_startup_sweep() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let root = holder.path().join("game");
    // The target already holds a non-empty folder, so the final rename of
    // the finished stage fails exactly as a locked or taken target would.
    std::fs::create_dir_all(root.join("versions/Pack/mods")).unwrap();
    let mut stage = pack_staging_directory(&root).unwrap();
    std::fs::write(stage.path().join("Pack.json"), b"{}").unwrap();
    std::fs::create_dir_all(stage.path().join("mods")).unwrap();
    std::fs::write(stage.path().join("mods/a.jar"), b"mod").unwrap();
    let (kept, _error) = publish_stage(&mut stage, &root.join("versions/Pack")).unwrap_err();
    drop(stage);
    assert!(kept.join("mods/a.jar").is_file(), "the complete stage is kept: {}", kept.display());
    assert!(
        kept.file_name().unwrap().to_string_lossy().starts_with(KEPT_STAGE_PREFIX),
        "{}",
        kept.display()
    );
    // A stage that could not even be renamed is kept by its marker.
    let mut marked = pack_staging_directory(&root).unwrap();
    marked.preserve();
    std::fs::write(marked.path().join(KEPT_STAGE_MARKER), b"").unwrap();
    let marked_path = marked.path().to_owned();
    drop(marked);
    let abandoned = pack_staging_directory(&root).unwrap();
    let abandoned_path = abandoned.path().to_path_buf();
    let mut abandoned = abandoned;
    abandoned.preserve();
    drop(abandoned);
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    cleanup_stale_pack_staging_at_startup(&state);
    assert!(kept.join("mods/a.jar").is_file(), "the folder the message names is still there");
    assert!(marked_path.is_dir(), "a marked stage is kept too");
    assert!(!abandoned_path.exists(), "an abandoned stage is still swept");
    assert!(root.join("versions/Pack/mods").is_dir(), "the taken target is untouched");
}

fn cache_bin(cache: &Path, key: &str) -> PathBuf {
    cache.join(format!("{:x}.bin", Sha1::digest(key.as_bytes())))
}

fn set_cache_used(path: &Path, when: std::time::SystemTime) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(when).unwrap();
}

#[test]
fn a_cache_hit_refreshes_last_use_and_survives_the_sweep() {
    let root = test_root();
    let state = import_fixture(&root);
    let cache_dir = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let bytes = b"cached modpack file";
    let sha512 = format!("{:x}", Sha512::digest(bytes));
    let cache = cache_dir.join(format!("{sha512}.bin"));
    fs::write(&cache, bytes).unwrap();
    set_cache_used(&cache, std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60));
    let expected = BTreeMap::from([("sha512".to_owned(), sha512.clone())]);
    let target = root.join("game/versions/Pack/mods/a.jar");
    let receipt = block_on(fetch_verified(&state, &[], &target, bytes.len() as u64, &expected)).unwrap();
    assert_eq!(receipt.size, bytes.len() as u64);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    let modified = fs::metadata(&cache).unwrap().modified().unwrap();
    let refreshed = std::time::SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age < Duration::from_secs(60));
    assert!(refreshed, "a cache hit refreshes the modified time");
    cleanup_stale_pack_staging(&state);
    assert!(cache.is_file(), "the sweep keeps the file the cache hit just used");
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_cache_sweep_removes_old_files_and_keeps_recent_ones() {
    let root = test_root();
    let state = import_fixture(&root);
    let cache_dir = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let old = cache_bin(&cache_dir, "old");
    let recent = cache_bin(&cache_dir, "recent");
    fs::write(&old, b"old").unwrap();
    fs::write(&recent, b"recent").unwrap();
    let now = std::time::SystemTime::now();
    set_cache_used(&old, now - Duration::from_secs(31 * 24 * 60 * 60));
    set_cache_used(&recent, now - Duration::from_secs(29 * 24 * 60 * 60));
    cleanup_stale_pack_staging(&state);
    assert!(!old.exists(), "a cached file unused for over 30 days is removed");
    assert!(recent.is_file(), "a cached file used within 30 days stays");
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_cache_sweep_skips_other_names_parts_folders_and_links() {
    let root = test_root();
    let state = import_fixture(&root);
    let cache_dir = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let removed = cache_bin(&cache_dir, "removed");
    let plain = cache_dir.join("notes.bin");
    let other_extension = cache_dir.join(format!("{:x}.txt", Sha1::digest(b"other")));
    let folder = cache_bin(&cache_dir, "folder");
    let parts = cache_dir.join(".parts");
    let part = parts.join("keep.part");
    fs::write(&removed, b"removed").unwrap();
    fs::write(&plain, b"user").unwrap();
    fs::write(&other_extension, b"user").unwrap();
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&parts).unwrap();
    fs::write(&part, b"part").unwrap();
    let outside_dir = root.join("outside");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside = outside_dir.join("keep.bin");
    fs::write(&outside, b"keep").unwrap();
    let link = cache_bin(&cache_dir, "link");
    #[cfg(windows)]
    let mut junction = None;
    #[cfg(windows)]
    match std::os::windows::fs::symlink_file(&outside, &link) {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == Some(1314) => {
            let target = root.join("linked-target");
            fs::create_dir(&target).unwrap();
            fs::write(target.join("keep.bin"), b"behind link").unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(link.to_string_lossy().replace('/', r"\"))
                .arg(target.to_string_lossy().replace('/', r"\"))
                .status()
                .unwrap();
            assert!(status.success(), "creating the junction failed");
            junction = Some(link.clone());
        }
        Err(error) => panic!("creating the file symlink failed: {error}"),
    }
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    for path in [&removed, &plain, &other_extension, &part, &outside] {
        set_cache_used(path, old);
    }
    crate::staging::make_directory_old(&folder);
    crate::staging::make_directory_old(&parts);
    cleanup_stale_pack_staging(&state);
    assert!(!removed.exists(), "the sweep still removes a matching unused entry");
    assert!(plain.is_file(), "a non-hash name is left alone");
    assert!(other_extension.is_file(), "a non-.bin name is left alone");
    assert!(folder.is_dir(), "a folder named like a cache entry is left alone");
    assert!(part.is_file() && parts.is_dir(), ".parts and its files are left alone");
    assert_eq!(fs::read(&outside).unwrap(), b"keep");
    assert!(fs::symlink_metadata(&link).is_ok(), "a link named like a cache entry is left alone");
    #[cfg(windows)]
    if let Some(link) = junction {
        let _ = fs::remove_dir(&link);
    }
    drop(state);
    cleanup(&root);
}

#[cfg(windows)]
#[test]
fn pack_cache_sweep_keeps_a_file_held_open() {
    let root = test_root();
    let state = import_fixture(&root);
    let cache_dir = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let held_path = cache_bin(&cache_dir, "held");
    let writing_path = cache_bin(&cache_dir, "writing");
    let free_path = cache_bin(&cache_dir, "free");
    let old = std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    for path in [&held_path, &writing_path, &free_path] {
        fs::write(path, b"cached").unwrap();
        set_cache_used(path, old);
    }
    let reader = fs::OpenOptions::new().read(true).open(&held_path).unwrap();
    let writer = fs::OpenOptions::new().write(true).open(&writing_path).unwrap();
    cleanup_stale_pack_staging(&state);
    assert!(held_path.is_file(), "a file another process has open stays");
    assert!(writing_path.is_file(), "a file being written stays");
    assert!(!free_path.exists(), "an unused unlocked old entry is removed");
    drop(reader);
    drop(writer);
    cleanup_stale_pack_staging(&state);
    assert!(!held_path.exists() && !writing_path.exists(), "released files are swept next time");
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_cache_sweep_does_not_run_under_the_pack_lock() {
    let root = test_root();
    let state = import_fixture(&root);
    let cache_dir = state.data_dir.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let old = cache_bin(&cache_dir, "locked-out");
    fs::write(&old, b"old").unwrap();
    set_cache_used(&old, std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60));
    let held = state.operation.try_lock().unwrap();
    cleanup_stale_pack_staging(&state);
    assert!(old.is_file(), "the cache sweep must not run while an install holds the lock");
    drop(held);
    cleanup_stale_pack_staging(&state);
    assert!(!old.exists(), "the sweep runs once the lock is free");
    drop(state);
    cleanup(&root);
}

#[test]
fn pack_cache_sweep_removes_the_oldest_above_the_size_cap() {
    let root = test_root();
    fs::create_dir_all(&root).unwrap();
    let cache_dir = root.join("pack-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let now = std::time::SystemTime::now();
    let paths: Vec<PathBuf> = ["oldest", "older", "newer", "newest"]
        .iter()
        .map(|label| cache_bin(&cache_dir, label))
        .collect();
    for (index, path) in paths.iter().enumerate() {
        fs::write(path, vec![0u8; 100]).unwrap();
        let used = now - Duration::from_secs(60 * (4 - index as u64));
        set_cache_used(path, used);
    }
    sweep_pack_cache_directory(
        &cache_dir,
        now,
        Duration::from_secs(30 * 24 * 60 * 60),
        250,
    );
    assert!(!paths[0].exists(), "the least recently used entry goes first");
    assert!(!paths[1].exists(), "the next oldest goes until the total fits");
    assert!(paths[2].is_file() && paths[3].is_file(), "the newer entries stay under the cap");
    cleanup(&root);
}

#[test]
fn aurora_import_avoids_loader_destinations() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let root = Path::new(&config.game_directory);
    for name in ["fabric-loader-0.16.9-1.21.1", "1.20.4-OptiFine_HD_U_I7"] {
        let folder = import_folder_name(&state, &config, root, name, "1.20.4").unwrap();
        assert!(!crate::instance_profiles::installer_shaped_folder_name(&folder), "{folder}");
    }
}

#[test]
fn aurora_import_avoids_retained_shared_settings() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let root = Path::new(&config.game_directory);
    let mut old = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", root, &config.game_directory, "vanilla", "",
    ).unwrap();
    old.isolated = false;
    old.hidden = true;
    let mut second = old.clone();
    second.version_id = "Aurora-É".into();
    second.id = crate::instance_records::version_instance_id(&config.game_directory, &second.version_id);
    state.update(|data| { data.instances.extend([old, second]); Ok(()) }).unwrap();
    for name in ["aurora", "Aurora-é"] {
        assert_eq!(import_folder_name(&state, &config, root, name, "1.20.4").unwrap(), format!("{name}-2"));
    }
}

#[test]
fn aurora_import_avoids_a_missing_loader_parent() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let root = Path::new(&config.game_directory);
    let mut child = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", &root.join("versions/Aurora"), &config.game_directory, "forge", "1",
    ).unwrap();
    child.kind = "managed".into();
    child.derived_from = Some("Legacy".into());
    state.update(|data| { data.instances.push(child); Ok(()) }).unwrap();
    assert_eq!(import_folder_name(&state, &config, root, "legacy", "1.20.4").unwrap(), "legacy-2");
}

#[test]
fn aurora_preview_cancelled_during_inventory_without_mods_stops() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let (state, instance) = shared_export_fixture(fixture.path());
    let state = Arc::new(state);
    let root = Path::new(&instance.game_directory);
    let task = state.control.begin("export", &instance.id, "Aurora").unwrap();
    let cancel = state.clone();
    let file = root.join("saves/Example/level.dat");
    fs::write(&file, vec![7; 384 * 1024]).unwrap();
    hook(&file, "sha256-chunk", move || cancel.control.cancel(&task));
    hook(&file, "sha256-chunk", || panic!("continued hashing the world after cancellation"));
    let result = block_on(build_shared_export_plan(&state, &instance, root, Default::default()));
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
}

#[test]
fn aurora_cancelled_cache_hit_does_not_stage_a_file() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let directory = state.data_dir.join("pack-cache");
    fs::create_dir_all(&directory).unwrap();
    let bytes = &vec![7u8; 384 * 1024];
    let sha512 = format!("{:x}", Sha512::digest(bytes));
    let cache = directory.join(format!("{sha512}.bin"));
    fs::write(&cache, bytes).unwrap();
    let expected = BTreeMap::from([("sha512".to_owned(), sha512)]);
    let target = holder.path().join("game/versions/Aurora/mods/a.jar");
    let task = state.control.begin("modpack", "Aurora", "Aurora").unwrap();
    let cancel = state.clone();
    hook(&cache, "pack-hash-chunk", move || cancel.control.cancel(&task));
    hook(&cache, "pack-hash-chunk", || panic!("continued hashing the cache after cancellation"));
    let result = block_on(fetch_verified(&state, &[], &target, bytes.len() as u64, &expected));
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(!target.exists() && cache.is_file());
}

#[test]
fn aurora_late_icon_cannot_attach_to_a_replacement() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let dir = holder.path().join("game/versions/Aurora");
    fs::create_dir_all(&dir).unwrap();
    let instance = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", &dir, &config.game_directory, "fabric", "0.16.9",
    ).unwrap();
    fs::write(dir.join(crate::pack_lock::LOCK), b"Aurora").unwrap();
    let mut result = PackImportResult {
        icon_url: None,
        lock_sha256: Some(crate::storage::sha256_bytes(b"Aurora")),
        instance: crate::instance_scan::register_version_instance(&state, instance).unwrap(),
        downloaded: 0, skipped_optional: 0, warnings: Vec::new(),
    };
    state.update(|data| { data.instances[0].created_at = "replacement".into(); Ok(()) }).unwrap();
    let server = RangeServer::new(vec![Scripted::ok(PACK_ICON_PNG, "fixture")]);
    let request = client(&state, true).unwrap().get(local(&server));
    block_on(keep_project_icon(&state, &mut result, Some(request)));
    assert!(state.snapshot().unwrap().instances[0].icon_path.is_none());
    assert!(!dir.join("icon.png").exists());
}

#[test]
fn aurora_final_pack_inventory_stops_on_the_first_cancelled_chunk() {
    let fixture = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(fixture.path());
    let game = fixture.path().join("game");
    let archive = fixture.path().join("Aurora.mrpack");
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Aurora",
        "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
    });
    write_zip_entries(&archive, &[
        ("modrinth.index.json", index.to_string().as_bytes()),
        ("overrides/config/large.dat", &vec![7; 384 * 1024]),
    ]);
    let task = state.control.begin("modpack", "Aurora", "Aurora").unwrap();
    let cancel = state.clone();
    let root = game.clone();
    set_import_install(move |deps| {
        let stage = fs::read_dir(root.join(PACK_STAGING_DIRECTORY)).unwrap()
            .flatten().map(|entry| entry.path()).find(|path| path.is_dir()).unwrap();
        let file = stage.join("config/large.dat");
        hook(&file, "sha256-chunk", move || cancel.control.cancel(&task));
        hook(&file, "sha256-chunk", || panic!("continued verifying after cancellation"));
        import_fabric_install(root)(deps)
    });
    let result = block_on(import_inner(None, &state, &archive, None, None, false, None));
    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
    assert!(!game.join("versions/Aurora").exists());
}

#[test]
fn aurora_late_icon_skips_a_pending_restore() {
    let holder = crate::staging::StagingDirectory::create(test_root()).unwrap();
    let state = import_fixture(holder.path());
    let config = state.snapshot().unwrap().config;
    let dir = holder.path().join("game/versions/Aurora");
    fs::create_dir_all(&dir).unwrap();
    let instance = crate::instance_scan::build_version_instance(
        "Aurora", "Aurora", &dir, &config.game_directory, "fabric", "0.16.9",
    ).unwrap();
    fs::write(dir.join(crate::pack_lock::LOCK), b"Aurora").unwrap();
    let mut result = PackImportResult {
        icon_url: None,
        lock_sha256: Some(crate::storage::sha256_bytes(b"Aurora")),
        instance: crate::instance_scan::register_version_instance(&state, instance).unwrap(),
        downloaded: 0, skipped_optional: 0, warnings: Vec::new(),
    };
    let recovery = state.data_dir.join("instance-backups").join(&result.instance.id);
    fs::create_dir_all(&recovery).unwrap();
    fs::write(recovery.join("restore-in-progress.json"), b"unfinished").unwrap();
    let server = RangeServer::new(vec![Scripted::ok(PACK_ICON_PNG, "fixture")]);
    let request = client(&state, true).unwrap().get(local(&server));
    block_on(keep_project_icon(&state, &mut result, Some(request)));
    assert!(state.snapshot().unwrap().instances[0].icon_path.is_none());
    assert!(!dir.join("icon.png").exists());
}

#[test]
fn aurora_interactive_pack_commands_do_not_await_the_icon() {
    let source = crate::storage::executable_source(include_str!("../modpacks.rs"));
    for command in ["async fn run_modrinth_modpack_command<", "pub async fn install_curseforge_modpack("] {
        let body = source.split_once(command).unwrap().1.split_once("\n}").unwrap().0;
        let unlocked = body.split_once("drop(_operation)").unwrap().1;
        assert!(!unlocked.split_once("Ok(pack)").unwrap().0.contains(".await"), "{command}");
        assert!(unlocked.contains("spawn_project_icon("));
    }
}
