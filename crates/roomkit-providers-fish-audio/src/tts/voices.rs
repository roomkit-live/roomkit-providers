//! Merge account voices with search results before applying RoomKit filters.
use super::{FishAudioTTSProvider, LABEL, Result};
use roomkit::voice::{VoiceInfo, filter_voices};
use roomkit_providers_speech::synthesis::catalog;
use serde_json::Value;

impl FishAudioTTSProvider {
    async fn models(&self, fields: &[(&str, &str)]) -> Result<Vec<VoiceInfo>> {
        let url = format!("{}/model", self.config.base_url.trim_end_matches('/'));
        let mut url = roomkit_providers_speech::synthesis::endpoint(&url)?;
        url.query_pairs_mut().extend_pairs(fields.iter().copied());
        let req = self
            .http
            .get(url.as_str())
            .await?
            .header("model", &self.config.model)
            .header("user-agent", "roomkit");
        let response = catalog(req, LABEL).await?;
        response
            .get("items")
            .and_then(Value::as_array)
            .ok_or("invalid Fish Audio catalogue")?
            .iter()
            .map(voice)
            .collect()
    }
    pub(super) async fn catalogue(
        &self,
        language: Option<&str>,
        gender: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<VoiceInfo>> {
        let mut voices = self
            .models(&[("self", "true"), ("page_size", "100")])
            .await?;
        let mut params = vec![("page_size", "100"), ("sort_by", "score")];
        let lang = language
            .unwrap_or_default()
            .split('-')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        if !lang.is_empty() {
            params.push(("language", &lang));
        }
        if let Some(q) = query.filter(|s| !s.is_empty()) {
            params.push(("title", q));
        }
        for item in self.models(&params).await? {
            if !voices.iter().any(|v| v.id == item.id) {
                voices.push(item);
            }
        }
        Ok(filter_voices(voices, language, gender, query))
    }
}
fn voice(row: &Value) -> Result<VoiceInfo> {
    let field = |key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let list = |key: &str| {
        row.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
    };
    let mut info = VoiceInfo::new(field("_id").ok_or("missing Fish Audio voice identifier")?);
    info.name = Some(field("title").unwrap_or(&info.id).into());
    info.description = field("description").map(str::to_owned);
    info.language = match list("languages").as_slice() {
        [] => None,
        [one] => Some((*one).into()),
        _ => Some("multilingual".into()),
    };
    let tags = list("tags");
    info.gender = ["female", "male"]
        .into_iter()
        .find(|gender| tags.iter().any(|s| s.eq_ignore_ascii_case(gender)))
        .map(str::to_owned);
    info.attributes.insert("tags".into(), tags.join(", "));
    info.attributes.insert(
        "visibility".into(),
        field("visibility").unwrap_or_default().into(),
    );
    if let Some(author) = row.pointer("/author/nickname").and_then(Value::as_str) {
        info.attributes.insert("author".into(), author.into());
    }
    Ok(info)
}
