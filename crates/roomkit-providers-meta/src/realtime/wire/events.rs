//! The wire uses the same nested envelope for speech, errors and delegation.
use super::super::delegation::required;
use super::{Event, MetaDelegation, Ordering, Result, STANDARD, Turn, error};
use base64::Engine;
use roomkit_realtime::{
    DelegationTarget,
    TranscriptionRole::{Assistant, User},
};
use serde_json::Value;

impl Turn {
    pub(super) fn end(&self, out: &mut Vec<Event>) {
        if self.active.swap(false, Ordering::AcqRel) {
            out.push(Event::Boundary(Assistant, false));
        }
    }
    pub(super) fn events(&mut self, frame: &Value) -> Result<Vec<Event>> {
        let kind = required(frame, "type")?;
        let msg = &frame["message"];
        if msg.get("type").is_some_and(|t| t != kind) {
            return Err("mismatched Muse event types".into());
        }
        let mut out = Vec::new();
        match kind {
            "input_audio_buffer.speech_started" => {
                // The service trims its own history. Flush the transport and
                // discard in-flight audio until the next response starts.
                self.interrupted = true;
                out.push(Event::Boundary(User, true));
            }
            "input_audio_buffer.speech_stopped" => out.push(Event::Boundary(User, false)),
            "conversation.item.input_audio_transcription.delta"
            | "conversation.item.input_audio_transcription.completed"
            | "response.output_audio_transcript.delta"
            | "response.output_audio_transcript.done" => {
                let role = if kind.starts_with("conversation.") {
                    User
                } else {
                    Assistant
                };
                let done = matches!(
                    kind,
                    "conversation.item.input_audio_transcription.completed"
                        | "response.output_audio_transcript.done"
                );
                let key = if done { "transcript" } else { "delta" };
                if let Some(text) = msg[key].as_str() {
                    out.push(Event::Transcript(role, text.into(), done));
                }
            }
            "response.created" => {
                self.interrupted = false;
                if !self.active.swap(true, Ordering::AcqRel) {
                    out.push(Event::Boundary(Assistant, true));
                }
            }
            "response.output_audio.delta"
                if !self.interrupted && self.active.load(Ordering::Acquire) =>
            {
                let data = STANDARD.decode(required(msg, "delta")?)?;
                if !data.len().is_multiple_of(2) {
                    return Err("Muse returned a partial PCM16 sample".into());
                }
                out.push(Event::Audio(data.into()));
            }
            "response.done" => {
                let response = &msg["response"];
                if response["status"] == "failed" {
                    out.push(Event::Error(
                        "response_failed".into(),
                        "Muse reply failed".into(),
                    ));
                }
                usage(response, &mut out);
                self.end(&mut out);
            }
            "conversation.delegation.created" => {
                let target = match self.mode {
                    MetaDelegation::Client => DelegationTarget::Integrator,
                    MetaDelegation::Responses => DelegationTarget::Hosted,
                    MetaDelegation::Disabled => return Ok(out),
                };
                out.push(Event::Delegation(
                    required(msg, "delegation_id")?.into(),
                    target,
                ));
            }
            "delegation.tool_call" if self.mode == MetaDelegation::Responses => {
                self.steps.collect(msg)?;
            }
            "delegation.response.done" if self.mode == MetaDelegation::Responses => {
                usage(msg, &mut out);
                self.steps.finish(msg, &mut out)?;
            }
            "error" => {
                let (code, reason) = error(msg, &self.secrets);
                out.push(Event::Error(code, reason));
            }
            "safety_violation" => out.push(Event::Error(
                "safety_violation".into(),
                "Meta blocked the input or response".into(),
            )),
            _ => {}
        }
        Ok(out)
    }
}
fn usage(msg: &Value, out: &mut Vec<Event>) {
    if let Some(fields) = msg["usage"].as_object() {
        out.push(Event::Usage(fields.clone()));
    }
}
