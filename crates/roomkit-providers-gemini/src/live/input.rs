//! Route deliberate inputs according to the audio state of their own socket.
use super::Result;
use roomkit_providers_client::realtime::{Socket, send};
use serde_json::{Value, json};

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
    pub(super) async fn write(self, socket: &mut Socket, audio_started: bool) -> Result<()> {
        if !audio_started {
            let (role, parts, silent) = match self {
                Self::Text { role, text, silent } => (role, vec![json!({"text":text})], silent),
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
                    ("user", parts, silent)
                }
            };
            return send(socket, &json!({"clientContent":{"turns":[{"role":role,"parts":parts}],"turnComplete":!silent}})).await;
        }

        // Realtime input has no role or turnComplete field. A video frame adds visual
        // context. Put the question after the frame so it refers to the new pixels.
        let (text, silent) = match self {
            Self::Text {
                role: "model",
                text,
                silent,
            } => (format!("[Assistant previously said] {text}"), silent),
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
