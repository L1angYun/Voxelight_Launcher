//! Only the interactive root accepts images. The renderer decodes the clipboard
//! into JPEG stills. Neither remote URLs nor file names cross this boundary.
use crate::instance_icon::PackIconFormat;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

const PREFIX: &str = "data:image/jpeg;base64,";
const COUNT: usize = 4;
const BYTES: usize = 512 * 1024;
const ENCODED: usize = BYTES.div_ceil(3) * 4;
pub(super) const BLOCK_BYTES: usize = COUNT * (ENCODED + 128);
pub(super) const REFUSED: &str = "assistant.imageRefused";
pub(super) const TOO_LARGE: &str = "assistant.imageTooLarge";

pub(super) fn validate(images: &[String]) -> Result<(), String> {
    if images.len() > COUNT {
        return Err(TOO_LARGE.into());
    }
    for url in images {
        let data = url.strip_prefix(PREFIX).ok_or(REFUSED)?;
        if data.len() > ENCODED {
            return Err(TOO_LARGE.into());
        }
        let bytes = STANDARD.decode(data).map_err(|_| REFUSED)?;
        if bytes.len() > BYTES {
            return Err(TOO_LARGE.into());
        }
        if PackIconFormat::from_bytes(&bytes) != Some(PackIconFormat::Jpeg) {
            return Err(REFUSED.into());
        }
    }
    Ok(())
}

pub(super) fn message(provider: &str, images: Vec<String>, text: &str) -> Value {
    let mut blocks = Vec::with_capacity(images.len() + 1);
    for url in images {
        blocks.push(if provider == "anthropic" {
            json!({"type":"image", "source":{
                "type":"base64", "media_type":"image/jpeg", "data": &url[PREFIX.len()..]
            }})
        } else {
            json!({"type":"image_url", "image_url":{"url":url}})
        });
    }
    if !text.trim().is_empty() {
        blocks.push(json!({"type":"text", "text":text.trim()}));
    }
    let mut message = json!({"role":"user"});
    message["content"] = Value::Array(blocks);
    message
}

pub(super) fn attached(message: &Value) -> bool {
    message["role"] == "user"
        && matches!(
            message["content"][0]["type"].as_str(),
            Some("image" | "image_url")
        )
}

// The transcript keeps the stills for the player. Later questions get the
// text and a marker only, never an implicit upload of earlier images.
pub(super) fn finish(message: &mut Value) {
    if attached(message) {
        let text = message["content"]
            .as_array()
            .and_then(|blocks| blocks.last())
            .and_then(|block| block["text"].as_str())
            .unwrap_or_default();
        message["content"] = Value::String(format!("[Images omitted]\n{text}"));
    }
}
