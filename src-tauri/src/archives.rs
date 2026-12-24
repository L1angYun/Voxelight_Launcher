//! Reading ZIP archives that came from elsewhere: how many entries, how large, which paths.

use crate::{state::LauncherState, storage::{checked_absolute, safe_join, validate_id}};
use serde::de::DeserializeOwned;
use std::{collections::HashSet, fs, io::{Read, Seek, SeekFrom}, path::Path};
use zip::ZipArchive;

pub(crate) const MAX_ZIP_BYTES: u64 = 32 * 1024 * 1024 * 1024;

pub(crate) const MAX_METADATA: usize = 16 * 1024 * 1024;

/// A path segment shaped like a Windows 8.3 short name (`~` then a digit).
/// Such a path may later resolve to another file through the alias, so the
/// lock never treats it as a managed download; matching too much only makes
/// the file an override, which is the safe side.
pub(crate) fn short_name_shaped(path: &str) -> bool {
    path.split('/').any(|part| {
        part.split('~')
            .skip(1)
            .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// Validate all ZIP member paths, case collisions, symlinks and total expanded size before extraction.
#[cfg(test)]
pub(crate) fn inspect_zip(archive: &Path) -> Result<(), String> {
    inspect_zip_limits(archive, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES)
}
#[cfg(test)]
pub(crate) fn inspect_zip_limits(
    archive: &Path,
    archive_limit: u64,
    total_limit: u64,
    file_limit: u64,
) -> Result<(), String> {
    inspect_zip_limits_controlled(archive, archive_limit, total_limit, file_limit, None)
}

pub(crate) fn inspect_zip_limits_controlled(
    archive: &Path,
    archive_limit: u64,
    total_limit: u64,
    file_limit: u64,
    state: Option<&LauncherState>,
) -> Result<(), String> {
    checked_absolute(archive)?;
    if fs::metadata(archive).map_err(|e| e.to_string())?.len() > archive_limit {
        return Err("压缩包大小超过此导入类型的限制".into());
    }
    let mut zip = open_zip_checked(archive)?;
    inspect_zip_reader(&mut zip, total_limit, file_limit, state)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZipPreflightError {
    TooManyEntries,
    DirectoryTooLarge,
    Invalid,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ZipDeclaration {
    entries: u64,
    directory_offset: u64,
    directory_size: u64,
}

/// Reads the ZIP end records before the parser builds its index, so a forged
/// header cannot request a large allocation or point outside the real file.
pub(crate) fn preflight_zip_file(
    file: &mut fs::File,
    max_entries: u64,
    max_directory_size: u64,
) -> Result<(), ZipPreflightError> {
    let declaration = declared_zip_directory(file)?;
    if declaration.entries > max_entries {
        return Err(ZipPreflightError::TooManyEntries);
    }
    if declaration.directory_size > max_directory_size {
        return Err(ZipPreflightError::DirectoryTooLarge);
    }
    let length = file.metadata().map_err(|_| ZipPreflightError::Invalid)?.len();
    if declaration.directory_offset > length
        || declaration.directory_size > length - declaration.directory_offset
    {
        return Err(ZipPreflightError::Invalid);
    }
    Ok(())
}

pub(crate) fn declared_zip_directory(file: &mut fs::File) -> Result<ZipDeclaration, ZipPreflightError> {
    const END: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const LOCATOR: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    let length = file.metadata().map_err(|_| ZipPreflightError::Invalid)?.len();
    // The reader searches the last 22 bytes plus the 64 KiB comment window and
    // tolerates a little trailing garbage. Include the locator and enough of
    // that window that a maximum-length comment still resolves its locator.
    let tail = length.min(22 + 65_535 + 20 + 1024) as usize;
    if tail < 22 {
        return Err(ZipPreflightError::Invalid);
    }
    let mut bytes = vec![0u8; tail];
    file.seek(SeekFrom::End(-(tail as i64))).map_err(|_| ZipPreflightError::Invalid)?;
    file.read_exact(&mut bytes).map_err(|_| ZipPreflightError::Invalid)?;
    let base = length - tail as u64;
    let at = (0..=tail - 22)
        .rev()
        .find(|&index| {
            bytes[index..index + 4] == END
                && index
                    + 22
                    + usize::from(u16::from_le_bytes([bytes[index + 20], bytes[index + 21]]))
                    <= tail
        })
        .ok_or(ZipPreflightError::Invalid)?;
    let entries_on_disk = u16::from_le_bytes([bytes[at + 8], bytes[at + 9]]);
    let mut entries = u64::from(u16::from_le_bytes([bytes[at + 10], bytes[at + 11]]));
    let mut directory_size =
        u64::from(u32::from_le_bytes(bytes[at + 12..at + 16].try_into().expect("four bytes")));
    let mut directory_offset =
        u64::from(u32::from_le_bytes(bytes[at + 16..at + 20].try_into().expect("four bytes")));
    let uses_zip64 = entries_on_disk == 0xFFFF
        || entries == 0xFFFF
        || directory_size == 0xFFFF_FFFF
        || directory_offset == 0xFFFF_FFFF;
    if uses_zip64 {
        if let Some(locator) = at
            .checked_sub(20)
            .filter(|&index| bytes[index..index + 4] == LOCATOR)
        {
            let locator_disk =
                u32::from_le_bytes(bytes[locator + 4..locator + 8].try_into().expect("four bytes"));
            let record_offset = u64::from_le_bytes(
                bytes[locator + 8..locator + 16].try_into().expect("eight bytes"),
            );
            let number_of_disks =
                u32::from_le_bytes(bytes[locator + 16..locator + 20].try_into().expect("four bytes"));
            let absolute_locator = base + locator as u64;
            if number_of_disks > 1
                || record_offset >= absolute_locator
                || record_offset > length
                || length - record_offset < 56
            {
                return Err(ZipPreflightError::Invalid);
            }
            let record =
                find_zip64_end_record(file, record_offset, absolute_locator, locator_disk)?;
            entries = record.entries;
            directory_size = record.directory_size;
            directory_offset = record.directory_offset;
        }
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| ZipPreflightError::Invalid)?;
    Ok(ZipDeclaration { entries, directory_offset, directory_size })
}

/// The locator stores the ZIP64 end record offset relative to the start of the
/// ZIP image, which a self-extracting prefix shifts. Scan the range between
/// that relative offset and the locator for the record the reader accepts.
pub(crate) fn find_zip64_end_record(
    file: &mut fs::File,
    start: u64,
    end: u64,
    locator_disk: u32,
) -> Result<ZipDeclaration, ZipPreflightError> {
    const END64: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
    const CHUNK: usize = 64 * 1024;
    let mut position = start;
    let mut carry: Vec<u8> = Vec::new();
    let mut fallback: Option<ZipDeclaration> = None;
    while position < end {
        let window_base = position - carry.len() as u64;
        let to_read = (end - position).min(CHUNK as u64) as usize;
        let mut chunk = vec![0u8; to_read];
        file.seek(SeekFrom::Start(position)).map_err(|_| ZipPreflightError::Invalid)?;
        file.read_exact(&mut chunk).map_err(|_| ZipPreflightError::Invalid)?;
        let mut window = Vec::with_capacity(carry.len() + chunk.len());
        window.extend_from_slice(&carry);
        window.extend_from_slice(&chunk);
        let mut offset = 0;
        while let Some(found) = window[offset..].windows(4).position(|bytes| bytes == END64) {
            let candidate = window_base + (offset + found) as u64;
            if candidate < end && candidate.checked_add(56).is_some_and(|take| take <= end) {
                let mut record = [0u8; 56];
                file.seek(SeekFrom::Start(candidate)).map_err(|_| ZipPreflightError::Invalid)?;
                file.read_exact(&mut record).map_err(|_| ZipPreflightError::Invalid)?;
                let record_size =
                    u64::from_le_bytes(record[4..12].try_into().expect("eight bytes"));
                let expected = end - candidate;
                if record[..4] == END64
                    && record_size >= 44
                    && record_size.saturating_add(12) == expected
                    && u32::from_le_bytes(record[16..20].try_into().expect("four bytes")) == 0
                    && u32::from_le_bytes(record[20..24].try_into().expect("four bytes"))
                        == locator_disk
                {
                    let entries_on_disk =
                        u64::from_le_bytes(record[24..32].try_into().expect("eight bytes"));
                    let entries =
                        u64::from_le_bytes(record[32..40].try_into().expect("eight bytes"));
                    if entries_on_disk == entries {
                        let declaration = ZipDeclaration {
                            entries,
                            directory_offset: u64::from_le_bytes(
                                record[48..56].try_into().expect("eight bytes"),
                            ),
                            directory_size: u64::from_le_bytes(
                                record[40..48].try_into().expect("eight bytes"),
                            ),
                        };
                        // Match the reader: a ZIP64 end record must be able to
                        // contain its declared central directory before itself.
                        // A decoy record in a self-extracting prefix is skipped.
                        let fits = entries
                            .checked_mul(46)
                            .and_then(|bytes| bytes.checked_add(declaration.directory_offset))
                            .is_some_and(|minimum| candidate >= minimum);
                        if fits {
                            return Ok(declaration);
                        }
                        fallback.get_or_insert(declaration);
                    }
                }
            }
            offset += found + 1;
        }
        let keep = window.len().min(3);
        carry = window[window.len() - keep..].to_vec();
        position += to_read as u64;
    }
    fallback.ok_or(ZipPreflightError::Invalid)
}

pub(crate) fn zip_preflight_message(error: ZipPreflightError) -> String {
    match error {
        ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".into(),
        ZipPreflightError::DirectoryTooLarge | ZipPreflightError::Invalid => {
            "文件不是有效 ZIP 压缩包".into()
        }
    }
}

pub(crate) fn open_zip_checked(path: &Path) -> Result<ZipArchive<fs::File>, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX)
        .map_err(zip_preflight_message)?;
    ZipArchive::new(file).map_err(|_| "文件不是有效 ZIP 压缩包".into())
}

pub(crate) fn inspect_zip_reader<R: std::io::Read + std::io::Seek>(
    zip: &mut ZipArchive<R>, total_limit: u64, file_limit: u64, state: Option<&LauncherState>,
) -> Result<(), String> {
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err("ZIP 文件数量超过限制".into());
    }
    let mut total = 0u64;
    let mut compressed_total = 0u64;
    let mut ratio_total = 0u64;
    let mut seen = HashSet::new();
    for n in 0..zip.len() {
        if let Some(state) = state { crate::file_inventory::sync_checkpoint(state)?; }
        let file = zip.by_index(n).map_err(|e| e.to_string())?;
        let entry_name = file.name().map_err(|e| e.to_string())?;
        let name = entry_name.trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        archive_relative(name)?;
        safe_join(Path::new("archive-validation-root"), name)?;
        if file
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("ZIP 包含符号链接，已拒绝导入".into());
        }
        if !seen.insert(name.to_lowercase()) {
            return Err("ZIP 包含重复或大小写冲突的路径".into());
        }
        total = total.checked_add(file.size()).ok_or("ZIP 大小溢出")?;
        if total > total_limit || file.size() > file_limit {
            return Err("ZIP 解压大小超过限制".into());
        }
        if file.compressed_size() > 0 {
            ratio_total = ratio_total.checked_add(file.size()).ok_or("ZIP 大小溢出")?;
            compressed_total = compressed_total
                .checked_add(file.compressed_size())
                .ok_or("ZIP 大小溢出")?;
        }
        if suspicious_ratio(file.size(), file.compressed_size()) {
            return Err("ZIP 压缩比例异常，拒绝解压".into());
        }
    }
    if suspicious_ratio(ratio_total, compressed_total) {
        return Err("ZIP 压缩比例异常，拒绝解压".into());
    }
    Ok(())
}

pub(crate) const MAX_ZIP_ENTRIES: usize = 100_000;

/// Entries above 1 MiB that expand more than 1000:1 (integer ratio) are refused.
pub(crate) fn suspicious_ratio(size: u64, compressed: u64) -> bool {
    size > 1024 * 1024 && compressed > 0 && size / compressed > 1000
}
pub(crate) fn archive_relative(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err("压缩包或清单包含不规范的相对路径".into());
    }
    for part in value.split('/') {
        validate_id(part)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn extract_zip_layer(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
) -> Result<(), String> {
    extract_zip_controlled(archive, destination, prefix, skip, None)
}
pub(crate) fn extract_zip_controlled(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
    state: Option<&LauncherState>,
) -> Result<(), String> {
    extract_zip_tracking(archive, destination, prefix, skip, state, None)
}

pub(crate) fn extract_zip_tracking(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
    state: Option<&LauncherState>,
    mut written_paths: Option<&mut HashSet<String>>,
) -> Result<(), String> {
    inspect_zip_limits_controlled(archive, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, state)?;
    checked_absolute(destination)?;
    let mut zip = open_zip_checked(archive)?;
    for n in 0..zip.len() {
        if let Some(state) = state {
            tokio::runtime::Handle::current().block_on(state.control.checkpoint())?;
        }
        let mut entry = zip.by_index(n).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let Some(relative) = name.strip_prefix(prefix) else {
            continue;
        };
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() || skip.contains(&relative) {
            continue;
        }
        let path = safe_join(destination, relative)?;
        if entry.is_dir() {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let expected = entry.size();
        let actual = std::io::copy(&mut (&mut entry).take(expected + 1), &mut output)
            .map_err(|_| "ZIP 文件读取或 CRC 校验失败")?;
        if actual != expected {
            return Err("ZIP 条目大小不一致".into());
        }
        if let Some(paths) = written_paths.as_deref_mut() {
            paths.insert(relative.to_lowercase());
        }
    }
    Ok(())
}
pub(crate) fn zip_json<T: DeserializeOwned>(archive: &Path, name: &str) -> Result<T, String> {
    let mut zip = open_zip_checked(archive)?;
    let mut file = zip
        .by_name(name)
        .map_err(|_| format!("压缩包缺少 {name}"))?;
    if file.size() > MAX_METADATA as u64 {
        return Err("整合包清单过大".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_METADATA {
        return Err("整合包清单解压后超过限制".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("整合包清单格式错误：{e}"))
}
pub(crate) fn has_entry(path: &Path, name: &str) -> Result<bool, String> {
    let mut zip = open_zip_checked(path)?;
    let found = zip.by_name(name).is_ok();
    Ok(found)
}
