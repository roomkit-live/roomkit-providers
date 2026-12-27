//! The offline reference catalog and the account's live voice list.
use super::{ElevenLabsTtsProvider, key_header};
use roomkit::{ChannelError, voice::VoiceInfo};
use serde_json::Value;

pub(super) async fn fetch(
    provider: &ElevenLabsTtsProvider,
) -> Result<Vec<VoiceInfo>, ChannelError> {
    let response = provider
        .client()
        .await?
        .get(provider.base.join("voices")?)
        .header("xi-api-key", key_header(&provider.config.api_key)?)
        .send()
        .await?;
    let json: Value = super::success(response)?.json().await?;
    json.get("voices")
        .and_then(Value::as_array)
        .ok_or("invalid ElevenLabs voices response")?
        .iter()
        .map(voice_info)
        .collect()
}
pub(super) fn voice_info(value: &Value) -> Result<VoiceInfo, ChannelError> {
    let mut voice = VoiceInfo::new(
        value["voice_id"]
            .as_str()
            .ok_or("ElevenLabs voice is missing its ID")?,
    );
    if let Some(labels) = value["labels"].as_object() {
        voice.attributes = labels
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_str().map_or_else(|| v.to_string(), str::to_owned),
                )
            })
            .collect();
    }
    voice.name = value["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    voice.language = voice.attributes.remove("language");
    voice.gender = voice.attributes.remove("gender");
    voice.accent = voice.attributes.remove("accent");
    voice.description = value["description"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| voice.attributes.remove("description"));
    if let Some(category) = value["category"].as_str().filter(|s| !s.is_empty()) {
        voice.attributes.insert("category".into(), category.into());
    }
    Ok(voice)
}
