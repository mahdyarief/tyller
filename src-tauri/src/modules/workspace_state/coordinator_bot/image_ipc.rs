use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

pub(crate) const FRAME: usize = journal::media::MAX_IMAGE + 1024;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Header {
    chat_id: Option<String>,
    space_id: String,
    activation_epoch: u64,
    generation: u64,
}

pub(crate) fn image_args(frame: &[u8]) -> Result<Value, String> {
    let end = frame
        .iter()
        .take(1024)
        .position(|&b| b == b'\n')
        .ok_or("invalid_image")?;
    let h: Header = serde_json::from_slice(&frame[..end]).map_err(|_| "invalid_image")?;
    let bytes = &frame[end + 1..];
    if bytes.is_empty() || bytes.len() > journal::media::MAX_IMAGE {
        return Err("invalid_image".into());
    }
    Ok(
        json!({"request":{"chatId":h.chat_id,"spaceId":h.space_id,"activationEpoch":h.activation_epoch,"action":{"kind":"addImage","generation":h.generation,"data":STANDARD.encode(bytes)}}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_frames_only_stage_one_image() {
        let mut body = br#"{"spaceId":"x","activationEpoch":2,"generation":1}
abc"#
            .to_vec();
        let args = image_args(&body).unwrap();
        assert_eq!(args["request"]["action"]["data"], "YWJj");
        assert_eq!(args["request"]["action"]["kind"], "addImage");
        body.resize(FRAME, 0);
        assert!(image_args(&body).is_err());
        assert!(image_args(b"{}\nx").is_err());
    }
}
