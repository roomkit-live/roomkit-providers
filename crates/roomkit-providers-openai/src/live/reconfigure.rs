use super::{
    OpenAILiveProvider, Result, append,
    config::{format_tools, speech_eagerness},
    policy::joined,
};
use roomkit::voice::VoiceSession;
use roomkit_realtime::{ConnectOptions, ReconfigureOptions};
use serde_json::json;
use std::sync::Arc;

impl OpenAILiveProvider {
    pub(super) async fn configure(
        &self,
        s: Arc<VoiceSession>,
        o: &ReconfigureOptions,
    ) -> Result<()> {
        let Some(c) = self.connection(&s) else {
            s.renegotiate();
            return self.open(s, &ConnectOptions::from(o)).await;
        };
        let mut saved = c.options.lock().await;
        let mut next = saved.clone();
        if let Some(p) = &o.system_prompt {
            next.system_prompt = Some(p.clone());
        }
        if let Some(v) = &o.voice {
            next.voice = Some(v.clone());
        }
        if let Some(tools) = &o.tools {
            self.config.check_tools(tools)?;
            next.tools = Some(tools.clone());
        }
        if let Some(config) = &o.provider_config {
            next.provider_config
                .get_or_insert_with(Default::default)
                .extend(config.clone());
        }
        let codec = |options: &ConnectOptions| {
            options
                .provider_config
                .as_ref()
                .and_then(|m| m.get("codec"))
                .cloned()
                .unwrap_or_else(|| json!("pcm"))
        };
        // Validate before closing a working session, even when its voice also changes.
        let timing_changed = speech_eagerness(&next)?.unwrap_or("medium")
            != speech_eagerness(&saved)?.unwrap_or("medium");
        if next.voice != saved.voice || codec(&next) != codec(&saved) || timing_changed {
            super::audio::Format::new(&next)?;
            drop(saved);
            c.stop().await;
            c.end_once();
            s.renegotiate();
            return self.open(s, &next).await;
        }
        let policy = self.config.policy(&next);
        let prompt = next
            .system_prompt
            .as_deref()
            .filter(|_| next.system_prompt != saved.system_prompt);
        if prompt.is_some() || policy != self.config.policy(&saved) {
            append::send(
                &c,
                "session.instructions.append",
                append::Context::Instructions,
                &joined(prompt, policy),
            )
            .await?;
            saved.system_prompt.clone_from(&next.system_prompt);
        }
        let tools = format_tools(next.tools.as_deref().unwrap_or_default());
        if self.config.delegation.hosted().is_some()
            && tools != format_tools(saved.tools.as_deref().unwrap_or_default())
        {
            c.send(json!({"type":"session.update","session":{"delegation":{"type":"responses","responses":{"tools":tools}}}})).await?;
        }
        *saved = next;
        Ok(())
    }
}
