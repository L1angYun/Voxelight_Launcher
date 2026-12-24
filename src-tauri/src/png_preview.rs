//! Small PNG pictures for the window: checked and turned into a data address.

use base64::{Engine, engine::general_purpose::STANDARD};
use crate::errors::content::{SCREENSHOT_INVALID, SCREENSHOT_TOO_LARGE};

pub(crate) fn png_preview_data(bytes: &[u8], max_dimension: u32) -> Result<String, String> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" {
        return Err(SCREENSHOT_INVALID.into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| "PNG 宽度无效")?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| "PNG 高度无效")?);
    if width == 0
        || height == 0
        || width > max_dimension
        || height > max_dimension
        || u64::from(width) * u64::from(height) > 64 * 1024 * 1024
    {
        return Err(SCREENSHOT_TOO_LARGE.into());
    }
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}
