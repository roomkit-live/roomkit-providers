//! Shared account and public voices. Cache only successful catalogues.
use super::GradiumTtsProvider;
use roomkit::{ChannelError, voice::VoiceInfo};
use roomkit_providers_speech::{remote::Http, synthesis::catalog};
use serde_json::Value;

impl GradiumTtsProvider {
    pub(super) async fn lookup(&self) -> Result<Vec<VoiceInfo>, ChannelError> {
        let http = Http::with_header("x-api-key".parse()?, "", &self.config.api_key)?;
        let url = self
            .url
            .strip_suffix("speech/tts")
            .ok_or("invalid Gradium endpoint")?
            .replacen("ws", "http", 1);
        let response = catalog(
            http.get(&format!("{url}voices/?limit=0&include_catalog=1"))
                .await?,
            "GradiumTTS",
        )
        .await?;
        response
            .get("voices")
            .unwrap_or(&response)
            .as_array()
            .ok_or("invalid Gradium catalogue")?
            .iter()
            .map(voice)
            .collect()
    }
}

fn voice(row: &Value) -> Result<VoiceInfo, ChannelError> {
    let text = |key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut voice = VoiceInfo::new(text("uid").ok_or("missing Gradium voice ID")?);
    voice.name = Some(text("name").unwrap_or_else(|| voice.id.clone()));
    voice.language = text("language");
    voice.gender = text("gender");
    voice.description = text("description");
    Ok(voice)
}
