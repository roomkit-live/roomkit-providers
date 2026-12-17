//! Route deliberate inputs according to the audio state of their own socket.
use super::{GeminiLiveConfig, Result};
use roomkit_providers_client::realtime::{Socket, send};
use serde_json::{Value, json};

fn previously_said(text: &str) -> String {
    format!("[Assistant previously said] {text}")
}

impl GeminiLiveConfig {
    /// Live 1 rejects model turns on `BidiGenerateContent`. Keep the speaker
    /// visible in the text for initial history, replay and direct injections.
    pub(super) fn text_turn(&self, role: &str, text: &str) -> Value {
        if self.is_live_1() && role == "model" {
            json!({"role":"user","parts":[{"text":previously_said(text)}]})
        } else {
            json!({"role":role,"parts":[{"text":text}]})
        }
    }
}

pub(super) enum Input {
    Text {
        role: &'static str,
        text: String,
        silent: bool,
    },
    Image {
        blob: Value,
        prompt: String,
        silent: bool,
    },
}

impl Input {
    pub(super) async fn write(
        self,
        socket: &mut Socket,
        audio_started: bool,
        config: &GeminiLiveConfig,
    ) -> Result<()> {
        // These models accept discrete context turns throughout a call. Keep a still
        // and its caption together: Gemini does not order realtime video against text.
        let image_turn = matches!(self, Self::Image { .. })
            && matches!(
                config.model_id(),
                "gemini-4-live" | "gemini-3.8-live" | "gemini-3.8-live-extended-thinking"
            );
        // Live 1 also accepts user text mid-stream, including silent context.
        if !audio_started || config.is_live_1() || image_turn {
            let (turn, silent) = match self {
                Self::Text { role, text, silent } => (config.text_turn(role, &text), silent),
                Self::Image {
                    blob,
                    prompt,
                    silent,
                } => {
                    let mut parts = Vec::new();
                    if !prompt.trim().is_empty() {
                        parts.push(json!({"text":prompt}));
                    }
                    parts.push(json!({"inlineData":blob}));
                    (json!({"role":"user","parts":parts}), silent)
                }
            };
            return send(
                socket,
                &json!({"clientContent":{"turns":[turn],"turnComplete":!silent}}),
            )
            .await;
        }

        // Older models only accept realtime inputs once microphone streaming begins.
        let (text, silent) = match self {
            Self::Text {
                role: "model",
                text,
                silent,
            } => (previously_said(&text), silent),
            Self::Text { text, silent, .. } => (text, silent),
            Self::Image {
                blob,
                prompt,
                silent,
            } => {
                send(socket, &json!({"realtimeInput":{"video":blob}})).await?;
                if !prompt.trim().is_empty() {
                    (prompt, silent)
                } else if silent {
                    return Ok(());
                } else {
                    (
                        "Respond to the image or images I just shared.".into(),
                        false,
                    )
                }
            }
        };
        let text = if silent {
            format!("[Context update, do not respond to this] {text}")
        } else {
            text
        };
        send(socket, &json!({"realtimeInput":{"text":text}})).await
    }
}
