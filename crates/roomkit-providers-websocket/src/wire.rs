use axum::extract::ws::Message;
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use bytes::Bytes;
use serde_json::{Value, json};

/// PCM frames may be binary or wrapped in a JSON audio message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioFormat {
    /// Raw mono PCM16, the default wire of the RoomKit voice client.
    #[default]
    Binary,
    /// A JSON text message whose data field contains base64 PCM.
    Base64Json,
}
/// Maximum bytes of PCM accepted from a participant in one message.
pub const MAX_INBOUND_AUDIO_FRAME_BYTES: usize = 256 * 1024;
/// Upper bound for a JSON envelope, including its base64 PCM and metadata.
pub const MAX_INBOUND_MESSAGE_BYTES: usize = 2 * MAX_INBOUND_AUDIO_FRAME_BYTES;

pub(super) fn audio(message: Message) -> Option<Bytes> {
    match message {
        Message::Binary(bytes) if bytes.len() <= MAX_INBOUND_AUDIO_FRAME_BYTES => Some(bytes),
        Message::Text(text) if text.len() <= MAX_INBOUND_MESSAGE_BYTES => {
            let event = serde_json::from_str::<Value>(&text).ok()?;
            if event.get("type").and_then(Value::as_str) != Some("audio") {
                return None;
            }
            let encoded = event.get("data").map_or(Some(""), Value::as_str)?;
            if encoded.len().saturating_mul(3) / 4 > MAX_INBOUND_AUDIO_FRAME_BYTES {
                return None;
            }
            decode_pcm(encoded).map(Into::into)
        }
        Message::Binary(_)
        | Message::Text(_)
        | Message::Close(_)
        | Message::Ping(_)
        | Message::Pong(_) => None,
    }
}
// Python's b64decode ignores non-alphabet ASCII and stops at the first
// completed padding group. An incomplete final group still needs padding.
fn decode_pcm(encoded: &str) -> Option<Vec<u8>> {
    const UNPADDED: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    if let Ok(bytes) = STANDARD.decode(encoded) {
        return Some(bytes);
    }
    if !encoded.is_ascii() {
        return None;
    }
    let mut digits = Vec::with_capacity(encoded.len());
    let mut padding = 0;
    for byte in encoded.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/') {
            digits.push(byte);
            padding = 0;
        } else if byte == b'=' && digits.len() % 4 >= 2 {
            padding += 1;
            if digits.len() % 4 + padding == 4 {
                return UNPADDED.decode(digits).ok();
            }
        }
    }
    if !digits.len().is_multiple_of(4) {
        return None;
    }
    UNPADDED.decode(digits).ok()
}
impl AudioFormat {
    pub(super) fn frame(self, data: Bytes) -> Message {
        match self {
            Self::Binary => Message::Binary(data),
            Self::Base64Json => Message::Text(
                json!({"type":"audio","data":STANDARD.encode(data)})
                    .to_string()
                    .into(),
            ),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_envelope_is_bounded_even_when_its_audio_is_short() {
        let payload = r#"{"type":"audio","data":"YQ=="}"#;
        let mut text = " ".repeat(MAX_INBOUND_MESSAGE_BYTES - payload.len()) + payload;
        assert_eq!(
            audio(Message::Text(text.clone().into())).as_deref(),
            Some(b"a".as_slice())
        );
        text.push(' ');
        assert!(audio(Message::Text(text.into())).is_none());
    }
    #[test]
    fn json_audio_observes_python_base64_padding_and_ignored_characters() {
        for (wire, expected) in [
            ("!", Some(&b""[..])),
            ("aG k=tail", Some(&b"hi"[..])),
            ("Zh==", Some(&b"f"[..])),
            ("aGk", None),
            ("é", None),
        ] {
            assert_eq!(decode_pcm(wire).as_deref(), expected);
        }
    }
    #[test]
    fn binary_and_base64_paths_bound_the_frame_before_decoding() {
        let b = Bytes::from(vec![0x81; MAX_INBOUND_AUDIO_FRAME_BYTES]);
        assert_eq!(audio(Message::Binary(b.clone())), Some(b));
        assert!(
            audio(Message::Binary(Bytes::from(vec![
                0;
                MAX_INBOUND_AUDIO_FRAME_BYTES
                    + 1
            ])))
            .is_none()
        );
        for format in [AudioFormat::Binary, AudioFormat::Base64Json] {
            let b = Bytes::from_static(&[0, 128, 255, 127]);
            assert_eq!(audio(format.frame(b.clone())), Some(b));
        }
        assert!(
            audio(AudioFormat::Base64Json.frame(Bytes::from(vec![
                0;
                MAX_INBOUND_AUDIO_FRAME_BYTES
                    + 1
            ])))
            .is_none()
        );
        for text in [
            "bad",
            r#"{"type":"audio","data":"Z"}"#,
            r#"{"type":"other"}"#,
        ] {
            assert!(audio(Message::Text(text.into())).is_none());
        }
    }
}
