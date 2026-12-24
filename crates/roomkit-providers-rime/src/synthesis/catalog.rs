use super::{Http, NAME, Result, VoiceInfo};
use roomkit_providers_speech::synthesis::catalog;
use serde_json::Value;
const URL: &str = "https://users.rime.ai/data/voices/voice_details.json";

pub(super) async fn list(http: &Http, model: &str) -> Result<Vec<VoiceInfo>> {
    let entries = catalog(http.public_get(URL).await?, NAME).await?;
    let rows = entries.as_array().ok_or("invalid Rime voice catalogue")?;
    Ok(rows
        .iter()
        .filter(|item| item["modelId"] == model)
        .filter_map(voice)
        .collect())
}

fn voice(row: &Value) -> Option<VoiceInfo> {
    let name = row["speaker"].as_str()?;
    let mut info = VoiceInfo::new(name);
    info.name = Some(name.into());
    info.language = row["lang"].as_str().map(|s| {
        match s {
            "eng" => "en",
            "fra" => "fr",
            "ger" => "de",
            "spa" => "es",
            "por" => "pt",
            "ita" => "it",
            "jpn" => "ja",
            "ara" => "ar",
            "hin" => "hi",
            "nld" => "nl",
            other => other,
        }
        .to_owned()
    });
    info.gender = row["gender"]
        .as_str()
        .filter(|g| !g.is_empty())
        .map(str::to_lowercase);
    info.accent = row["dialect"].as_str().map(str::to_owned);
    info.description = row["genre"]
        .as_array()
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    info.attributes
        .insert("modelId".into(), row["modelId"].as_str()?.into());
    Some(info)
}

#[cfg(test)]
mod tests {
    #[test]
    fn maps_voice_metadata() {
        let row = serde_json::json!({"modelId":"coda","speaker":"example","gender":"FEMALE","lang":"eng","genre":["news","books"]});
        let info = super::voice(&row).unwrap();
        assert_eq!(info.language.as_deref(), Some("en"));
        assert_eq!(info.gender.as_deref(), Some("female"));
        assert_eq!(info.description.as_deref(), Some("news, books"));
        assert_eq!(info.attributes["modelId"], "coda");
    }
}
