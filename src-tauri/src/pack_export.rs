//! Sharing an instance as a modpack.

use crate::{
    archives::{MAX_METADATA, inspect_zip_limits_controlled},
    file_inventory::FileRecord, instance_dependencies::export_dependencies,
    managed_pack::{MAX_ARCHIVE_BYTES, hashes_controlled},
    models::Instance, modrinth_pack::pack_selection,
    pack_files::{MAX_PACK_BYTES, RemoveOnDrop, allowed_download, client},
    pack_versions::{API, ApiVersion, json_response},
    path_grants::{PathGrants, PathUse},
    staged_pack::{PackFile, PackIndex},
    state::LauncherState,
    storage::{checked_absolute, safe_join},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest;
use std::{collections::{BTreeMap, HashMap}, fs, io::Write, path::Path, sync::Arc};
use tauri::State;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PackExportResult {
    pub path: String,
    pub download_files: usize,
    pub override_files: usize,
    pub warnings: Vec<String>,
}

pub(crate) fn credential_path(relative: &str) -> bool {
    relative.split('/').any(|part| {
        let part = part.to_ascii_lowercase();
        [
            "account",
            "token",
            "secret",
            "password",
            "credential",
            "auth",
            "cookie",
            "session",
        ]
        .iter()
        .any(|word| part.contains(word))
    })
}
pub(crate) fn include_shared_config(record: &FileRecord, include_configs: Option<bool>) -> bool {
    include_configs.unwrap_or(false) && ["config/", "defaultconfigs/", "kubejs/", "scripts/"].iter().any(|prefix| record.relative.starts_with(prefix))
}

pub(crate) fn without_disabled(value: &str) -> &str {
    if value.to_ascii_lowercase().ends_with(".disabled") {
        &value[..value.len() - 9]
    } else {
        value
    }
}
pub(crate) fn is_mod(relative: &str) -> bool {
    relative.starts_with("mods/")
        && without_disabled(relative)
            .to_ascii_lowercase()
            .ends_with(".jar")
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedExportOptions {
    pub(crate) include_configs: bool,
    pub(crate) include_resource_packs: bool,
    pub(crate) include_shader_packs: bool,
    pub(crate) include_saves: bool,
    pub(crate) include_owned_assets: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExcludedExportFile {
    pub(crate) path: String,
    pub(crate) reason: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedExportPreview {
    pub(crate) download_references: Vec<String>,
    pub(crate) bundled_files: Vec<String>,
    pub(crate) excluded_files: Vec<ExcludedExportFile>,
    pub(crate) fingerprint: String,
}

pub(crate) struct SharedExportPlan {
    pub(crate) preview: SharedExportPreview,
    files: Vec<FileRecord>,
    index_files: Vec<PackFile>,
    raw_files: Vec<FileRecord>,
}

pub(crate) fn shareable_extra(record: &FileRecord, options: SharedExportOptions) -> Result<bool, &'static str> {
    let name = &record.relative;
    if credential_path(name) { return Err("credentialName"); }
    let allow = include_shared_config(record, Some(options.include_configs))
        || options.include_saves && name.starts_with("saves/");
    if allow && without_disabled(name).to_ascii_lowercase().ends_with(".jar") {
        return Err("unmappedJar");
    }
    Ok(allow)
}

pub(crate) async fn build_shared_export_plan(
    state: &LauncherState,
    instance: &Instance,
    root: &Path,
    options: SharedExportOptions,
) -> Result<SharedExportPlan, String> {
    crate::instance_guards::require_no_pending_restore_for(state, instance)?;
    let root_for_scan = root.to_path_buf();
    let checkpoint = state.control.blocking_checkpoint();
    let files = tokio::task::spawn_blocking(move || {
        crate::file_inventory::collect_with_checkpoint(
            &root_for_scan, crate::file_inventory::InventoryScope::Instance, &checkpoint,
        )
    })
        .await.map_err(|error| error.to_string())??;
    let mut hash_matches = HashMap::<String, Vec<(FileRecord, String)>>::new();
    let mut excluded_files = Vec::new();
    let mut raw_files = Vec::new();
    for record in &files {
        let path = &record.relative;
        if credential_path(path) {
            excluded_files.push(ExcludedExportFile { path: path.clone(), reason: "credentialName" });
        } else if is_mod(path)
            || options.include_resource_packs && path.starts_with("resourcepacks/")
            || options.include_shader_packs && path.starts_with("shaderpacks/") {
            state.control.checkpoint().await?;
            let file = safe_join(root, path)?;
            let checkpoint = state.control.blocking_checkpoint();
            let (sha1, sha512, size) = tokio::task::spawn_blocking(move || hashes_controlled(&file, &checkpoint, None))
                .await.map_err(|error| error.to_string())??;
            if size != record.size { return Err("导出期间资源文件发生变化".into()); }
            hash_matches.entry(sha512).or_default().push((record.clone(), sha1));
        } else {
            match shareable_extra(record, options) {
                Ok(true) => raw_files.push(record.clone()),
                Ok(false) => excluded_files.push(ExcludedExportFile { path: path.clone(), reason: "notSelected" }),
                Err(reason) => excluded_files.push(ExcludedExportFile { path: path.clone(), reason }),
            }
        }
    }
    let api = client(&state, false)?;
    let hashes: Vec<_> = hash_matches.keys().cloned().collect();
    let mut mappings = HashMap::<String, ApiVersion>::new();
    for chunk in hashes.chunks(100) {
        let request = api.post(format!("{API}/version_files"))
            .json(&json!({"algorithm":"sha512","hashes":chunk}));
        let result: HashMap<String, ApiVersion> = crate::resource_tasks::task_metadata(state, json_response(request)).await?;
        mappings.extend(result);
    }
    let mut index_files = Vec::new();
    for (hash, records) in hash_matches {
        let mapped = mappings.get(&hash).and_then(|version| version.files.iter()
            .find(|file| file.hashes.get("sha512").is_some_and(|value| value.eq_ignore_ascii_case(&hash))));
        for (record, sha1) in records {
            if let Some(file) = mapped {
                allowed_download(&file.url)?;
                index_files.push(PackFile { path: record.relative, hashes: BTreeMap::from([("sha1".into(), sha1), ("sha512".into(), hash.clone())]),
                    downloads: vec![file.url.clone()], file_size: record.size, env: None });
            } else if !is_mod(&record.relative) && options.include_owned_assets {
                raw_files.push(record);
            } else {
                excluded_files.push(ExcludedExportFile { path: record.relative, reason: "unmapped" });
            }
        }
    }
    index_files.sort_by(|a, b| a.path.cmp(&b.path));
    raw_files.sort_by(|a, b| a.relative.cmp(&b.relative));
    excluded_files.sort_by(|a, b| a.path.cmp(&b.path));
    // The confirmation covers export inventory hashes, actual reference URLs
    // and content choices; a change between approval and export must be shown again.
    let fingerprint = format!("{:x}", sha2::Sha256::digest(serde_json::to_vec(&(
        &instance.id, &instance.version_id, options, &files, &index_files, &raw_files, &excluded_files,
    )).map_err(|error| error.to_string())?));
    let preview = SharedExportPreview {
        download_references: index_files.iter().map(|file| file.path.clone()).collect(),
        bundled_files: std::iter::once("modrinth.index.json".to_owned()).chain(raw_files.iter()
            .map(|file| format!("overrides/{}", file.relative))).collect(),
        excluded_files, fingerprint,
    };
    state.control.checkpoint().await?;
    Ok(SharedExportPlan { preview, files, index_files, raw_files })
}

#[tauri::command]
pub async fn plan_modrinth_export(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    options: SharedExportOptions,
    request_id: Option<String>,
) -> crate::errors::AppResult<SharedExportPreview> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            let data = state.snapshot()?;
            let instance = crate::instance_guards::instance(&data, &instance_id)?;
            let directory = crate::instance_paths::game_directory(&data.config, &instance.version_id, Some(&instance))?;
            let root = state.games.require_directory_stopped(&directory, Some(&instance_id), false)?;
            let task = state.control.begin_with_display("export", &instance_id, "检查共享整合包清单", &instance.name)?;
            let result = build_shared_export_plan(&state, &instance, &root, options).await;
            state.control.finish(&task, result.as_ref().err().map(String::as_str));
            Ok(result?.preview)
        })
        .await
}

#[tauri::command]
pub async fn export_modrinth_modpack(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    output_path: String,
    name: Option<String>,
    options: SharedExportOptions,
    confirmed_fingerprint: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackExportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let output = grants.consume(PathUse::PackWrite, &output_path, &window)?;
            let _operation = state.operation.lock().await;
            let instance = crate::instance_guards::instance(&state.snapshot()?, &instance_id)?;
            let task = state.control.begin_with_display(
                "export",
                &instance_id,
                "导出 Modrinth 整合包",
                &instance.name,
            )?;
            let result = export_confirmed_shared_pack(
                &state,
                &instance,
                &output,
                name,
                options,
                &confirmed_fingerprint,
            )
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

pub(crate) fn check_export_size(size: u64, limit: u64) -> Result<(), String> {
    if size > limit {
        return Err(format!("{}{size}\t{limit}", crate::errors::SHARED_EXPORT_SIZE_PREFIX));
    }
    Ok(())
}

pub(crate) async fn export_confirmed_shared_pack(
    state: &Arc<LauncherState>,
    instance: &Instance,
    output: &Path,
    name: Option<String>,
    options: SharedExportOptions,
    confirmed_fingerprint: &str,
) -> Result<PackExportResult, String> {
    let config = state.snapshot()?.config;
    let directory = crate::instance_paths::game_directory(&config, &instance.version_id, Some(instance))?;
    let root = state.games.require_directory_stopped(&directory, Some(&instance.id), false)?;
    let output = checked_absolute(output)?;
    if output
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("mrpack"))
    {
        return Err("整合包导出路径须以 .mrpack 结尾".into());
    }
    if output.exists() || output.starts_with(&root) {
        return Err("导出目标已存在或位于实例内部，请另选文件名和目录".into());
    }
    let plan = build_shared_export_plan(state, instance, &root, options).await?;
    if plan.preview.fingerprint != confirmed_fingerprint {
        return Err("instance.exportPreviewChanged".into());
    }
    let SharedExportPlan {
        preview,
        files,
        index_files,
        raw_files,
    } = plan;
    let warnings = preview
        .excluded_files
        .iter()
        .filter(|file| file.reason != "notSelected")
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    let index=PackIndex{format_version:1,game:"minecraft".into(),version_id:uuid::Uuid::new_v4().to_string(),name:name.unwrap_or_else(||instance.name.clone()),
            summary:Some("Exported by VoxelightLauncher; mods are download references, never bundled without permission.".into()),files:index_files,dependencies:export_dependencies(state,instance)?};
    let metadata = serde_json::to_vec_pretty(&index).map_err(|e| e.to_string())?;
    check_export_size(metadata.len() as u64, MAX_METADATA as u64)?;
    let bundled = raw_files.iter().map(|file| file.size).sum::<u64>();
    let downloads = index.files.iter().map(|file| file.file_size).sum::<u64>();
    for size in raw_files.iter().map(|file| file.size).chain(index.files.iter().map(|file| file.file_size)) {
        check_export_size(size, MAX_ARCHIVE_BYTES)?;
    }
    // The ZIP contains the index, while the installed pack contains its downloads.
    check_export_size(bundled + metadata.len() as u64, MAX_PACK_BYTES)?;
    check_export_size(bundled + downloads, MAX_PACK_BYTES)?;
    pack_selection(&index, false)?;
    let parent = output.parent().ok_or("导出目录无效")?;
    checked_absolute(parent)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = safe_join(
        parent,
        &format!(".mrpack-export-{}.part", uuid::Uuid::new_v4()),
    )?;
    let result = PackExportResult {
        path: crate::storage::display_profile_path(&output),
        download_files: index.files.len(),
        override_files: raw_files.len(),
        warnings,
    };
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let folder = temporary.parent().ok_or("导出目录无效")?;
        let space = crate::disk_space::ArchiveSpace::new(folder, &crate::disk_space::available_space);
        let write = || {
            crate::file_inventory::sync_checkpoint(&state)?;
            let file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            let _cleanup = RemoveOnDrop(temporary.clone());
            let mut zip = ZipWriter::new(space.file(file));
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .unix_permissions(0o644);
            zip.start_file("modrinth.index.json", options)
                .map_err(|e| e.to_string())?;
            zip.write_all(&metadata).map_err(|e| e.to_string())?;
            for record in &raw_files {
                crate::file_inventory::sync_checkpoint(&state)?;
                zip.start_file(
                    format!("overrides/{}", record.relative),
                    options.large_file(record.size >= u32::MAX as u64),
                )
                .map_err(|e| e.to_string())?;
                let input = fs::File::open(safe_join(&root, &record.relative)?).map_err(|e| e.to_string())?;
                crate::content::copy_content(&state, input, &mut zip)?;
            }
            zip.finish()
                .map_err(|e| e.to_string())?
                .sync_all()
                .map_err(|e| e.to_string())?;
            check_export_size(fs::metadata(&temporary).map_err(|e| e.to_string())?.len(), MAX_ARCHIVE_BYTES)?;
            inspect_zip_limits_controlled(
                &temporary, MAX_ARCHIVE_BYTES, MAX_PACK_BYTES, MAX_ARCHIVE_BYTES, Some(&state),
            )?;
            let latest = crate::file_inventory::collect_instance_files_controlled(&root, Some(&state))?;
            if latest != files {
                return Err("导出期间实例发生变化，请关闭游戏后重试".into());
            }
            if output.exists() {
                return Err("导出期间出现同名文件，现有文件未覆盖".into());
            }
            crate::file_inventory::sync_checkpoint(&state)?;
            crate::storage::publish_archive_file(&temporary, &output).map_err(|e| e.to_string())
        };
        write().map_err(|error: String| space.explain(bundled, error))
    }).await.map_err(|error| error.to_string())??;
    Ok(result)
}
