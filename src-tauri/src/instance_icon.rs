use crate::{
    instances, models::Instance,
    path_grants::{PathGrants, PathUse, choose_launcher_path},
    state::LauncherState, storage,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, io::Read, path::Path, sync::Arc};
use tauri::State;


pub(crate) const PACK_ICON_LIMIT: usize = 512 * 1024;
pub(crate) const PACK_ICON_SUBDIRECTORY: &str = ".voxelight-icon";
const CUSTOM_ICON_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackIconFormat {
    Png,
    Jpeg,
    WebP,
}

impl PackIconFormat {
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if png_image(bytes).is_some() {
            Some(Self::Png)
        } else if jpeg_frame(bytes).is_some() {
            Some(Self::Jpeg)
        } else if webp_image(bytes).is_some() {
            Some(Self::WebP)
        } else {
            None
        }
    }

    pub(crate) fn file_name(self) -> &'static str {
        match self {
            Self::Png => "icon.png",
            Self::Jpeg => "icon.jpg",
            Self::WebP => "icon.webp",
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::WebP => "image/webp",
        }
    }
}

fn png_image(bytes: &[u8]) -> Option<()> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let size = bytes.get(16..24)?;
    if size[..4] == [0; 4] || size[4..] == [0; 4] {
        return None;
    }
    let mut chunks = bytes.get(33..)?;
    let mut has_image_data = false;
    loop {
        let length = u32::from_be_bytes(chunks.get(..4)?.try_into().ok()?) as usize;
        let kind = chunks.get(4..8)?;
        let tail = chunks.get(length.checked_add(12)?..)?;
        if kind == b"IEND" {
            return (has_image_data && chunks == b"\0\0\0\0IEND\xaeB`\x82").then_some(());
        }
        has_image_data |= kind == b"IDAT" && length != 0;
        chunks = tail;
    }
}

fn jpeg_frame(bytes: &[u8]) -> Option<()> {
    // Walk segment lengths to the first scan. The EOI marker is outside its data.
    let mut segments = bytes.strip_prefix(b"\xff\xd8")?.strip_suffix(b"\xff\xd9")?;
    let mut saw_frame = false;
    loop {
        segments = segments.strip_prefix(b"\xff")?;
        if segments.first() == Some(&0xff) {
            continue;
        }
        let marker = *segments.first()?;
        if marker == 0xd9 {
            return None;
        }
        let length = usize::from(u16::from_be_bytes(segments.get(1..3)?.try_into().ok()?));
        if length < 2 {
            return None;
        }
        let body = segments.get(3..length + 1)?;
        segments = &segments[length + 1..];
        if marker == 0xda {
            let components = usize::from(*body.first()?);
            return (saw_frame
                && components != 0
                && body.len() == 4 + 2 * components
                && !segments.is_empty())
            .then_some(());
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let size = body.get(1..5)?;
            let components = usize::from(*body.get(5)?);
            saw_frame = size[..2] != [0; 2]
                && size[2..] != [0; 2]
                && components != 0
                && body.len() == 6 + 3 * components;
        }
    }
}

fn webp_chunk(bytes: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let (kind, rest) = bytes.split_at_checked(4)?;
    let (size, rest) = rest.split_at_checked(4)?;
    let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
    let (payload, rest) = rest.split_at_checked(size)?;
    Some((kind, payload, rest.get(size % 2..)?))
}

fn webp_frame(kind: &[u8], payload: &[u8]) -> bool {
    match kind {
        b"VP8 " => payload.len() > 10 && payload[0] & 1 == 0 && payload[3..6] == *b"\x9d\x01\x2a",
        b"VP8L" => payload.len() > 5 && payload[0] == 0x2f && payload[4] & 0xe0 == 0,
        _ => false,
    }
}

fn webp_animation_frame(payload: &[u8]) -> Option<()> {
    let (header, chunks) = payload.split_at_checked(16)?;
    if header[15] & 0xfc != 0 {
        return None;
    }
    let (kind, payload, rest) = webp_chunk(chunks)?;
    let (kind, payload, rest) = if kind == b"ALPH" && !payload.is_empty() {
        let image = webp_chunk(rest)?;
        if image.0 != b"VP8 " {
            return None;
        }
        image
    } else {
        (kind, payload, rest)
    };
    (rest.is_empty() && webp_frame(kind, payload)).then_some(())
}

fn webp_image(bytes: &[u8]) -> Option<()> {
    let (size, content) = bytes.strip_prefix(b"RIFF")?.split_at_checked(4)?;
    if u32::from_le_bytes(size.try_into().ok()?) as usize != content.len() {
        return None;
    }
    let (kind, header, mut chunks) = webp_chunk(content.strip_prefix(b"WEBP")?)?;
    if kind != b"VP8X" {
        return (chunks.is_empty() && webp_frame(kind, header)).then_some(());
    }
    if header.len() != 10 {
        return None;
    }
    let animated = header[0] & 2 != 0;
    let mut has_frame = false;
    while !chunks.is_empty() {
        let (kind, payload, rest) = webp_chunk(chunks)?;
        if animated && kind == b"ANMF" {
            webp_animation_frame(payload)?;
            has_frame = true;
        } else if !animated {
            has_frame |= webp_frame(kind, payload);
        }
        chunks = rest;
    }
    has_frame.then_some(())
}

pub(crate) fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let path = crate::storage::checked_absolute(path).ok()?;
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

/// Only paths the pack installer can assign, relative to its instance directory.
pub(crate) fn pack_icon_relative<'a>(directory: &Path, path: &'a Path) -> Option<&'a Path> {
    let relative = path.strip_prefix(directory).ok()?;
    match relative.parent()?.to_str()? {
        "" | PACK_ICON_SUBDIRECTORY => {}
        _ => return None,
    }
    matches!(
        relative.file_name()?.to_str()?,
        "icon.png" | "icon.jpg" | "icon.webp"
    )
    .then_some(relative)
}

fn read_shown_icon(state: &LauncherState, instance_id: &str, icon_path: Option<&str>) -> Option<String> {
    let record = instances::instance(&state.snapshot().ok()?, instance_id).ok()?;
    icon_path
        .and_then(|path| read_saved_icon(state, &record, path))
        .or_else(|| folder_icon(&record))
}

/// The icon another launcher keeps in the version's own folder. Only read,
/// never stored: the file belongs to that launcher.
fn folder_icon(record: &Instance) -> Option<String> {
    if !record.is_version_folder() {
        return None;
    }
    let root = crate::storage::configured_game_root(Path::new(&record.game_folder)).ok()?;
    let folder = storage::safe_join(&root, &format!("versions/{}", record.version_id)).ok()?;
    // PCL names every format Logo.png; HMCL and most packs use icon.*.
    ["PCL/Logo.png", "icon.png", "icon.jpg", "icon.jpeg", "icon.webp"]
        .iter()
        .find_map(|name| read_icon(&storage::safe_join(&folder, name).ok()?, true))
}

fn read_saved_icon(state: &LauncherState, record: &Instance, icon_path: &str) -> Option<String> {
    if record.icon_path.as_deref() != Some(icon_path) {
        return None;
    }
    let path = Path::new(icon_path);
    let custom = path.parent()? == state.data_dir.join("instance-icons");
    if !custom {
        pack_icon_relative(Path::new(&record.game_directory), path)?;
    }
    read_icon(path, custom)
}

fn read_icon(path: &Path, custom: bool) -> Option<String> {
    let bytes = read_bounded(
        path,
        if custom {
            CUSTOM_ICON_LIMIT
        } else {
            PACK_ICON_LIMIT
        },
    )?;
    let media_type = match PackIconFormat::from_bytes(&bytes) {
        Some(format) => format.media_type(),
        None if custom && bytes.len() >= 22 && bytes.starts_with(b"\0\0\x01\0") => "image/x-icon",
        None => return None,
    };
    Some(format!(
        "data:{media_type};base64,{}",
        STANDARD.encode(bytes)
    ))
}

/// Only the picker supplies a preview path. Save still needs the same grant.
#[tauri::command]
pub async fn choose_instance_icon(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
) -> crate::errors::AppResult<Option<(String, Option<String>)>> {
    let choice = choose_launcher_path(window.clone(), grants.clone(), PathUse::InstanceIcon, None).await?;
    let Some(path) = choice.and_then(|mut paths| paths.pop()) else {
        return Ok(None);
    };
    let selected = grants.peek(PathUse::InstanceIcon, &path, &window)?;
    let preview = tokio::task::spawn_blocking(move || read_icon(&selected, true))
        .await
        .ok()
        .flatten();
    Ok(Some((path, preview)))
}

/// Serve a saved icon without granting WebView access to arbitrary local files.
#[tauri::command]
pub async fn read_instance_icon(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    icon_path: Option<String>,
) -> crate::errors::AppResult<Option<String>> {
    let state = state.inner().clone();
    Ok(
        tokio::task::spawn_blocking(move || read_shown_icon(&state, &instance_id, icon_path.as_deref()))
            .await
            .ok()
            .flatten(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Persisted;

    #[test]
    fn icon_headers_without_image_payload_are_rejected() {
        let jpeg = b"\xff\xd8\xff\xc0\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0\xff\xd9";
        let webp = b"RIFF\x17\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0x";
        assert!(PackIconFormat::from_bytes(jpeg).is_none());
        let empty_scan = [
            &jpeg[..jpeg.len() - 2],
            b"\xff\xda\0\x08\x01\x01\0\0\x3f\0\xff\xd9",
        ]
        .concat();
        assert!(PackIconFormat::from_bytes(&empty_scan).is_none());
        assert!(PackIconFormat::from_bytes(webp).is_none());
    }

    #[test]
    fn extended_webp_requires_a_bounded_still_or_animation_frame() {
        let still = STANDARD.decode("UklGRlIAAABXRUJQVlA4WAoAAAAQAAAAAQAAAQAAQUxQSAUAAAAAgICAgABWUDggJgAAAJABAJ0BKgIAAgABQCYlAE6XQACM0AD+9SdfbsXbqt9fAFPEgAAA").unwrap();
        let mut animated = STANDARD.decode(concat!(
            "UklGRsIAAABXRUJQVlA4WAoAAAASAAAAAQAAAQAAQU5JTQYAAAAAAAAAAABBTk1GTAAAAAAAAAAAAAEAAAEAADIAAAJBTFBIBQAAAACAgICAAFZQOCAmAAAAMAEAnQEqAgACAAFAJiUAAIwwAP71J1/+LuxHGTw/+vvKHYkwAABBTk1GQgAAAAAAAAAAAAEAAAEAADIAAABWUDggKgAA",
            "ADQBAJ0BKgIAAgAAACYloAADcAD+9Ykf//i0P7ef8GtzX//sX7A/iWNAAA==",
        )).unwrap();
        for bytes in [&still, &animated] {
            assert!(matches!(
                PackIconFormat::from_bytes(bytes),
                Some(PackIconFormat::WebP)
            ));
        }

        // The first animated frame's image chunk may not consume the next frame.
        let kind = animated
            .windows(4)
            .position(|bytes| bytes == b"VP8 ")
            .unwrap();
        animated[kind + 4..kind + 8].copy_from_slice(&100u32.to_le_bytes());
        assert!(PackIconFormat::from_bytes(&animated).is_none());
    }

    #[test]
    fn native_icon_reads_are_scoped_to_the_saved_instance_and_managed_files() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-icon-tests");
        fs::create_dir_all(&fixtures).unwrap();
        let owned =
            crate::staging::StagingDirectory::create(fixtures.join(uuid::Uuid::new_v4().to_string()))
                .unwrap();
        let root = owned.path();
        let data_dir = root.join("data");
        let pack_dir = root.join("versions/pack");
        let pack = pack_dir.join("icon.png");
        let custom = data_dir.join("instance-icons/custom.ico");
        let outside = root.join("outside.png");
        let icon_data = include_bytes!("../icons/32x32.png");
        for (path, bytes) in [
            (&pack, icon_data.as_slice()),
            (&custom, include_bytes!("../icons/icon.ico").as_slice()),
            (&outside, icon_data.as_slice()),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let records =
            [("pack", &pack), ("custom", &custom), ("outside", &outside)].map(|(id, path)| {
                Instance {
                    id: id.into(),
                    icon_path: Some(path.to_string_lossy().into_owned()),
                    game_directory: pack_dir.to_string_lossy().into_owned(),
                    ..Instance::default()
                }
            });
        let state = LauncherState::test_fixture(
            data_dir,
            Persisted {
                instances: records.into(),
                ..Persisted::default()
            },
            crate::storage::test_client(),
        );
        let read = |id, path: &Path| read_shown_icon(&state, id, Some(path.to_str().unwrap()));
        assert_eq!(
            read("pack", &pack),
            Some(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(icon_data)
            ))
        );
        assert!(read("custom", &custom)
            .unwrap()
            .starts_with("data:image/x-icon;base64,"));
        assert_eq!(read("pack", &custom), None);
        assert_eq!(read("outside", &outside), None);
        assert_eq!(read_icon(&outside, true), read("pack", &pack));
        fs::File::options().write(true).open(&outside).unwrap().set_len(CUSTOM_ICON_LIMIT as u64 + 1).unwrap();
        assert_eq!(read_icon(&outside, true), None);
        fs::remove_file(&pack).unwrap();
        assert_eq!(read("pack", &pack), None);
    }

    #[test]
    fn a_version_without_its_own_icon_shows_the_one_another_launcher_keeps_in_its_folder() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-icon-tests");
        fs::create_dir_all(&fixtures).unwrap();
        let owned =
            crate::staging::StagingDirectory::create(fixtures.join(uuid::Uuid::new_v4().to_string()))
                .unwrap();
        let game = owned.path().join("game");
        let png = include_bytes!("../icons/32x32.png").as_slice();
        // PCL keeps every format under this one name.
        let webp = STANDARD.decode("UklGRlIAAABXRUJQVlA4WAoAAAAQAAAAAQAAAQAAQUxQSAUAAAAAgICAgABWUDggJgAAAJABAJ0BKgIAAgABQCYlAE6XQACM0AD+9SdfbsXbqt9fAFPEgAAA").unwrap();
        let files = [
            ("PCL", "PCL/Logo.png", webp.as_slice()),
            ("PCL", "icon.png", png),
            ("HMCL", "icon.png", png),
            ("Damaged", "PCL/Logo.png", b"not an image".as_slice()),
            ("Damaged", "icon.png", png),
            ("Plain", "Plain.json", b"{}".as_slice()),
        ];
        for (version, name, bytes) in files {
            let path = game.join("versions").join(version).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        // A version that shares the game folder still has a folder of its own.
        let record = |version: &str| Instance {
            id: version.into(),
            version_id: version.into(),
            kind: "version".into(),
            game_folder: game.to_string_lossy().into_owned(),
            game_directory: game.to_string_lossy().into_owned(),
            ..Instance::default()
        };
        let mut instances = ["PCL", "HMCL", "Damaged", "Plain"].map(record).to_vec();
        instances.push(Instance { id: "managed".into(), kind: "managed".into(), ..record("PCL") });
        instances.push(Instance { id: "outside".into(), version_id: "../versions/PCL".into(), ..record("PCL") });
        let state = LauncherState::test_fixture(
            owned.path().join("data"),
            Persisted { instances, ..Persisted::default() },
            crate::storage::test_client(),
        );
        let read = |id: &str, path: Option<&str>| read_shown_icon(&state, id, path);
        let data = |kind: &str, bytes: &[u8]| Some(format!("data:image/{kind};base64,{}", STANDARD.encode(bytes)));
        assert_eq!(read("PCL", None), data("webp", &webp));
        assert_eq!(read("HMCL", None), data("png", png));
        assert_eq!(read("Damaged", None), data("png", png));
        assert_eq!(read("Plain", None), None);
        assert_eq!(read("managed", None), None);
        assert_eq!(read("outside", None), None);
        // A chosen icon that is gone leaves the folder's icon, not an empty place.
        assert_eq!(read("PCL", Some("missing.png")), data("webp", &webp));
        fs::remove_file(game.join("versions/PCL/PCL/Logo.png")).unwrap();
        assert_eq!(read("PCL", None), data("png", png));
        assert!(state.snapshot().unwrap().instances.iter().all(|instance| instance.icon_path.is_none()));
    }
}
