//! The offline presets and the authenticated, paginated account catalogue.
use super::{LABEL, Result, Service};
use roomkit::voice::{VoiceInfo, filter_voices};
use roomkit_providers_speech::synthesis::{catalog, endpoint};
use serde_json::Value;
use std::collections::HashSet;

impl Service {
    pub(super) async fn voices(
        &self,
        language: Option<&str>,
        gender: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<VoiceInfo>> {
        let mut page = None;
        let mut seen = HashSet::new();
        let mut voices = Vec::new();
        loop {
            let mut url = endpoint(&format!("{}/voices", self.base))?;
            url.query_pairs_mut().append_pair("page_size", "1000");
            if let Some(token) = page.as_deref() {
                url.query_pairs_mut().append_pair("page_token", token);
            }
            let value = catalog(self.http.get(url.as_str()).await?, LABEL).await?;
            if let Some(items) = value.get("voices").and_then(Value::as_array) {
                for item in items {
                    voices.push(info(item)?);
                }
            }
            let Some(next) = value
                .get("next_page_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                break;
            };
            if seen.len() >= 100 || !seen.insert(next.to_owned()) {
                return Err("invalid Gemini catalogue pagination".into());
            }
            page = Some(next.to_owned());
        }
        Ok(filter_voices(voices, language, gender, query))
    }
}
pub(super) fn info(row: &Value) -> Result<VoiceInfo> {
    let field = |name: &str| {
        row[name]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut info = VoiceInfo::new(
        field("id")
            .or_else(|| field("key"))
            .ok_or("missing Gemini voice identifier")?,
    );
    info.name = field("display_name");
    info.language = field("language_code");
    info.gender = field("gender");
    info.accent = field("accent");
    info.description = field("description");
    for key in [
        "persona",
        "context",
        "region_code",
        "model",
        "key",
        "type",
        "pitch",
        "expire_time",
    ] {
        if let Some(value) = field(key) {
            info.attributes.insert(key.into(), value);
        }
    }
    Ok(info)
}
pub(super) fn presets() -> Vec<VoiceInfo> {
    [
        ("Zephyr", "Bright"),
        ("Puck", "Upbeat"),
        ("Charon", "Informative"),
        ("Kore", "Firm"),
        ("Fenrir", "Excitable"),
        ("Leda", "Youthful"),
        ("Orus", "Firm"),
        ("Aoede", "Breezy"),
        ("Callirrhoe", "Easy-going"),
        ("Autonoe", "Bright"),
        ("Enceladus", "Breathy"),
        ("Iapetus", "Clear"),
        ("Umbriel", "Easy-going"),
        ("Algieba", "Smooth"),
        ("Despina", "Smooth"),
        ("Erinome", "Clear"),
        ("Algenib", "Gravelly"),
        ("Rasalgethi", "Informative"),
        ("Laomedeia", "Upbeat"),
        ("Achernar", "Soft"),
        ("Alnilam", "Firm"),
        ("Schedar", "Even"),
        ("Gacrux", "Mature"),
        ("Pulcherrima", "Forward"),
        ("Achird", "Friendly"),
        ("Zubenelgenubi", "Casual"),
        ("Vindemiatrix", "Gentle"),
        ("Sadachbia", "Lively"),
        ("Sadaltager", "Knowledgeable"),
        ("Sulafat", "Warm"),
    ]
    .into_iter()
    .map(|(name, description)| {
        let mut voice = VoiceInfo::new(name);
        voice.name = Some(name.into());
        voice.description = Some(description.into());
        voice
    })
    .collect()
}
