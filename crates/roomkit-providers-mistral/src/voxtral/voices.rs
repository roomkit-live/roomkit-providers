//! Offline Voxtral 3 presets and the paginated account voice list.
use super::{Http, Result, Value, VoiceInfo};
use roomkit_providers_speech::synthesis::catalog;
use std::collections::HashSet;

pub(super) fn presets() -> Vec<VoiceInfo> {
    [
        ("voice_478", "Sheila", "en-US", "female"),
        ("voice_447", "Margaret", "en-US", "female"),
        ("voice_3150", "James", "en-US", "male"),
        ("voice_485", "Rob", "en-US", "male"),
        ("voice_590", "Harriet", "en-GB", "female"),
        ("voice_1787", "Mary", "en-GB", "female"),
        ("voice_1786", "Sky", "en-GB", "female"),
        ("voice_3149", "Hugo", "en-GB", "male"),
        ("voice_3147", "Howard", "en-GB", "male"),
        ("voice_591", "Fred", "en-GB", "male"),
        ("voice_1788", "David", "en-GB", "male"),
        ("voice_592", "Marie", "fr", "female"),
        ("voice_3137", "Manon", "fr", "female"),
        ("voice_589", "Lea", "fr", "female"),
        ("voice_3141", "Camille", "fr", "female"),
        ("voice_479", "Maryam", "ar", "female"),
        ("voice_3143", "Jordi", "ca", "male"),
        ("voice_481", "Heidi", "de", "female"),
        ("voice_483", "Elena", "es", "female"),
        ("voice_3153", "Himanshu", "hi", "male"),
        ("voice_3139", "Ananya", "hi", "female"),
        ("voice_3146", "Olivia", "hu", "female"),
        ("voice_482", "Lorenzo", "it", "male"),
        ("voice_3133", "Haruto", "ja", "male"),
        ("voice_3136", "Sung", "ko", "male"),
        ("voice_3135", "Jin", "ko", "male"),
        ("voice_3145", "Lotte", "nl", "female"),
        ("voice_3134", "Lars", "no", "male"),
        ("voice_3154", "Leon", "pl", "male"),
        ("voice_480", "Gabriela", "pt", "female"),
        ("voice_3155", "Irina", "ro", "female"),
        ("voice_3132", "Tatiana", "ru", "female"),
        ("voice_3138", "Oran", "tr", "male"),
        ("voice_3140", "Taras", "uk", "male"),
        ("voice_3144", "Huong", "vi", "female"),
        ("voice_3142", "Mei", "zh", "female"),
    ]
    .into_iter()
    .map(|(id, name, lang, gender)| VoiceInfo {
        name: Some(name.into()),
        language: Some(lang.into()),
        gender: Some(gender.into()),
        ..VoiceInfo::new(id)
    })
    .collect()
}

fn info(entry: &Value) -> Result<VoiceInfo> {
    let field = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let id = field("slug")
        .or_else(|| field("id"))
        .ok_or("missing Voxtral voice id")?;
    let mut voice = VoiceInfo::new(id);
    voice.name = field("name").map(str::to_owned);
    voice.gender = field("gender").map(str::to_owned);
    voice.description = field("description").map(str::to_owned);
    for key in ["type", "kind", "age"] {
        if let Some(value) = field(key) {
            voice.attributes.insert(key.into(), value.into());
        }
    }
    if let Some(languages) = entry.get("languages").and_then(Value::as_array) {
        voice.language = match languages.as_slice() {
            [] => None,
            [one] => one.as_str().map(|s| {
                s.split_once(['_', '-']).map_or_else(
                    || s.to_ascii_lowercase(),
                    |(lang, region)| {
                        format!(
                            "{}-{}",
                            lang.to_ascii_lowercase(),
                            region.to_ascii_uppercase()
                        )
                    },
                )
            }),
            _ => Some("multilingual".into()),
        };
    }
    Ok(voice)
}

pub(super) async fn load(http: &Http, base: &str) -> Result<Vec<VoiceInfo>> {
    let url = format!("{base}/v2/audio/voices");
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut token: Option<String> = None;
    loop {
        let mut page_url = super::endpoint(&url)?;
        page_url.query_pairs_mut().append_pair("limit", "100");
        if let Some(page) = token.take() {
            page_url.query_pairs_mut().append_pair("page_token", &page);
        }
        let request = http.get(page_url.as_str()).await?;
        let body = catalog(request, "VoxtralTTS").await?;
        let entries = body
            .get("data")
            .and_then(Value::as_array)
            .ok_or("invalid Voxtral voices")?;
        for entry in entries {
            result.push(info(entry)?);
        }
        let Some(next) = body
            .get("next_page_token")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
        else {
            return Ok(result);
        };
        if seen.len() >= 1000 || next.len() > 4096 || !seen.insert(next.to_owned()) {
            return Err("invalid voice catalogue pagination".into());
        }
        token = Some(next.to_owned());
    }
}
