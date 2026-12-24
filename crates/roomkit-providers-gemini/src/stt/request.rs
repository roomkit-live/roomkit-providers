//! Dedicated recognizers use `transcription_config`, multimodal models use a JSON schema.
use super::GeminiSTTConfig;
use serde_json::{Value, json};

impl GeminiSTTConfig {
    pub(super) fn request(&self, audio: &Value) -> Value {
        if self.dedicated() {
            let mut mode = serde_json::Map::new();
            mode.insert("type".into(), json!("verbatim"));
            if self.diarize {
                mode.insert("diarization_mode".into(), json!("speaker"));
            }
            if self.word_timestamps {
                mode.insert("timestamp_granularities".into(), json!(["word"]));
            }
            let mode = if self.mode.eq_ignore_ascii_case("smart") {
                json!("smart")
            } else {
                Value::Object(mode)
            };
            let mut config = serde_json::Map::new();
            config.insert("mode".into(), mode);
            if let Some(lang) = &self.language {
                config.insert("language_codes".into(), json!([lang]));
            }
            if !self.custom_vocabulary.is_empty() {
                config.insert("custom_vocabulary".into(), json!(self.custom_vocabulary));
            }
            return json!({"model":self.model,"input":[audio],"generation_config":{"transcription_config":config}});
        }
        let schema = json!({"type":"object","required":["language","segments"],"properties":{
            "language":{"type":"string","description":"Spoken language as a BCP-47 code"},
            "segments":{"type":"array","items":{"type":"object","required":["speaker","start","end","text"],"properties":{
                "speaker":{"type":"string"},"text":{"type":"string"},"start":{"type":"string"},"end":{"type":"string"}
            }}}
        }});
        json!({"model":self.model,"input":[audio,{"type":"text","text":self.prompt_text()}],
            "response_format":{"type":"text","mime_type":"application/json","schema":schema}})
    }

    fn prompt_text(&self) -> String {
        let mut lines = vec![
            "Transcribe the recording verbatim.".to_owned(),
            "Return only what is spoken. Do not summarise, translate, or comment.".to_owned(),
            "Timestamps are MM:SS measured from the start of the recording.".to_owned(),
        ];
        lines.push(if self.diarize {
            "Label each speaker \"Speaker 1\", \"Speaker 2\", and so on, in order of first appearance, and keep a label attached to the same voice throughout."
        } else {
            "The recording has one speaker. Label every segment \"Speaker 1\"."
        }.into());
        if let Some(lang) = &self.language {
            lines.push(format!("The recording is in {lang}."));
        }
        if !self.custom_vocabulary.is_empty() {
            lines.push(format!(
                "Spell these terms exactly as written when they are spoken: {}.",
                self.custom_vocabulary.join(", ")
            ));
        }
        if let Some(extra) = &self.prompt {
            lines.push(extra.clone());
        }
        lines.join("\n")
    }
}
