//! One prompt per session. The audio content stays open while text and tools
//! use short, independently named content blocks.
use crate::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) struct Prompt {
    pub(super) name: Uuid,
    audio: Uuid,
    pub(super) frame_bytes: usize,
}

impl Prompt {
    #[expect(
        clippy::indexing_slicing,
        reason = "All three writes target JSON objects created here."
    )]
    pub(super) fn start(o: &ConnectOptions) -> Result<(Self, Vec<Value>)> {
        if !o.server_vad {
            return Err("Nova Sonic requires server VAD".into());
        }
        let temperature = o.temperature.unwrap_or(0.7);
        if !(0.0..=1.0).contains(&temperature) {
            return Err("Nova Sonic temperature must be between 0 and 1".into());
        }
        let sensitivity = o
            .provider_config
            .as_ref()
            .and_then(|c| c.get("endpointing_sensitivity"))
            .map_or(Some("MEDIUM"), Value::as_str)
            .ok_or("invalid endpointing_sensitivity")?
            .to_ascii_uppercase();
        if !matches!(sensitivity.as_str(), "HIGH" | "MEDIUM" | "LOW") {
            return Err("expected high, medium or low endpointing_sensitivity".into());
        }
        let voice = o.voice.as_deref().unwrap_or("tiffany");
        if voice.trim().is_empty() {
            return Err("empty Nova Sonic voice".into());
        }
        let input = pcm(o.input_sample_rate)?;
        let mut output = pcm(o.output_sample_rate)?;
        output["voiceId"] = json!(voice);
        let prompt = Self {
            name: Uuid::new_v4(),
            audio: Uuid::new_v4(),
            frame_bytes: (o.input_sample_rate as usize * 32 / 1000) * 2,
        };
        let mut start = json!({"promptName":prompt.name, "audioOutputConfiguration":output,
            "textOutputConfiguration":{"mediaType":"text/plain"}});
        if let Some(tools) = &o.tools
            && !tools.is_empty()
        {
            let specs = tools.iter().map(spec).collect::<Result<Vec<_>>>()?;
            start["toolUseOutputConfiguration"] = json!({"mediaType":"application/json"});
            start["toolConfiguration"] = json!({"tools":specs});
        }
        let mut setup = vec![
            json!({"event":{"sessionStart":{
                "inferenceConfiguration":{"maxTokens":2048,"topP":0.9,"temperature":temperature},
                "turnDetectionConfiguration":{"endpointingSensitivity":sensitivity}
            }}}),
            json!({"event":{"promptStart":start}}),
        ];
        if let Some(instructions) = o.system_prompt.as_deref().filter(|s| !s.is_empty()) {
            setup.extend(prompt.text(instructions, false));
        }
        setup.push(json!({"event":{"contentStart":{"promptName":prompt.name,
            "contentName":prompt.audio,"type":"AUDIO","role":"USER","interactive":true,
            "audioInputConfiguration":input}}}));
        Ok((prompt, setup))
    }

    pub(super) fn audio(&self, pcm: &[u8]) -> Value {
        json!({"event":{"audioInput":{"promptName":self.name,"contentName":self.audio,
            "content":STANDARD.encode(pcm)}}})
    }

    pub(super) fn text(&self, text: &str, interactive: bool) -> [Value; 3] {
        let id = Uuid::new_v4();
        let role = if interactive { "USER" } else { "SYSTEM" };
        [
            json!({"event":{"contentStart":{"promptName":self.name,"contentName":id,
                "type":"TEXT","role":role,"interactive":interactive,
                "textInputConfiguration":{"mediaType":"text/plain"}}}}),
            json!({"event":{"textInput":{"promptName":self.name,"contentName":id,"content":text}}}),
            self.end(id),
        ]
    }

    pub(super) fn result(&self, call: &str, content: &str) -> [Value; 3] {
        let id = Uuid::new_v4();
        [
            json!({"event":{"contentStart":{"promptName":self.name,"contentName":id,
                "type":"TOOL","role":"TOOL","interactive":false,
                "toolResultInputConfiguration":{"toolUseId":call,"type":"TEXT",
                    "textInputConfiguration":{"mediaType":"text/plain"}}}}}),
            json!({"event":{"toolResult":{"promptName":self.name,"contentName":id,"content":content}}}),
            self.end(id),
        ]
    }

    fn end(&self, id: Uuid) -> Value {
        json!({"event":{"contentEnd":{"promptName":self.name,"contentName":id}}})
    }

    pub(super) fn finish(&self) -> [Value; 3] {
        [
            self.end(self.audio),
            json!({"event":{"promptEnd":{"promptName":self.name}}}),
            json!({"event":{"sessionEnd":{}}}),
        ]
    }
}

fn pcm(rate: u32) -> Result<Value> {
    if !matches!(rate, 8000 | 16000 | 24000) {
        return Err("Nova Sonic requires PCM16 at 8000, 16000 or 24000 Hz".into());
    }
    Ok(
        json!({"mediaType":"audio/lpcm","sampleRateHertz":rate,"sampleSizeBits":16,
        "channelCount":1,"encoding":"base64","audioType":"SPEECH"}),
    )
}

fn spec(tool: &Value) -> Result<Value> {
    if tool.get("type").is_some_and(|t| t != "function") {
        return Err("Nova Sonic supports only function tools".into());
    }
    let function = tool.get("function").unwrap_or(tool);
    let name = function["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("missing Sonic function name")?;
    let schema = roomkit_ai::declared_parameters(function.get("parameters"));
    Ok(
        json!({"toolSpec":{"name":name, "description":function["description"].as_str().unwrap_or(name),
        "inputSchema":{"json":schema.to_string()}}}),
    )
}
