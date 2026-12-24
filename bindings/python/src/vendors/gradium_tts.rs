//! Gradium synthesis and dialogue options.
use crate::tts::{Deltas, Packets, Voices, turns};
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::{AudioChunk, TtsProvider};
use roomkit_providers_client::items::{items, next};
use roomkit_providers_gradium::{GradiumTtsConfig, GradiumTtsProvider};
use serde_json::{Map, Value};
use std::sync::Arc;

#[derive(serde::Deserialize)]
struct Options {
    region: String,
    voice_id: String,
    model_name: String,
    output_format: String,
    turn_gap: Option<u8>,
    padding_bonus: Option<f64>,
    temperature: Option<f64>,
    cfg_coef: Option<f64>,
    rewrite_rules: Option<String>,
    json_config: Option<Map<String, Value>>,
}
fn build(config: &str, mut keys: Keys) -> Result<GradiumTtsProvider, String> {
    let opts: Options =
        serde_json::from_str(config).map_err(|_| "invalid Gradium speech options")?;
    let mut settings = opts.json_config.unwrap_or_default();
    for (key, val) in [
        ("temp", opts.temperature),
        ("cfg_coef", opts.cfg_coef),
        ("padding_bonus", opts.padding_bonus),
    ] {
        if let Some(val) = val {
            settings.entry(key).or_insert(val.into());
        }
    }
    if let Some(rules) = opts.rewrite_rules {
        settings.entry("rewrite_rules").or_insert(rules.into());
    }
    let mut provider = GradiumTtsProvider::new(GradiumTtsConfig {
        api_key: keys.remove("api_key").flatten().unwrap_or_default(),
        region: opts.region,
        voice_id: opts.voice_id,
        model_name: opts.model_name,
        output_format: opts.output_format,
    })
    .map_err(|e| e.to_string())?;
    if let Some(gap) = opts.turn_gap.filter(|_| !settings.contains_key("turn_gap")) {
        provider = provider.with_turn_gap(gap).map_err(|e| e.to_string())?;
    }
    #[cfg(feature = "testing")]
    let provider = crate::tts_peer::direct(provider, config, GradiumTtsProvider::point_at)?;
    Ok(provider.with_settings(settings))
}
pub(super) struct Gradium;
impl TtsVendor for Gradium {
    const NAME: &'static str = "gradium";
    fn build(config: &str, keys: Keys, _: Option<&str>) -> Result<Arc<dyn TtsProvider>, String> {
        Ok(Arc::new(build(config, keys)?))
    }

    fn events(
        config: &str,
        keys: Keys,
        voices: Voices,
        separate: bool,
        input: Deltas,
    ) -> Result<(String, Packets), String> {
        let provider = build(config, keys)?;
        let label = provider.name().to_owned();
        let output = items(move |out| async move {
            let mut events = provider.dialogue_events(Box::pin(turns(input)), &voices, separate);
            while let Some(event) = next(&mut events).await {
                out.give(event.map(|e| {
                    let info = (e.speaker, e.start_s, e.stop_s, e.text);
                    (
                        e.audio
                            .unwrap_or_else(|| AudioChunk::new(Vec::new().into())),
                        Some(info),
                    )
                }))
                .await;
            }
            let mut end = AudioChunk::new(Vec::new().into());
            end.is_final = true;
            out.give(Ok((end, None))).await;
        });
        Ok((label, output))
    }
}
