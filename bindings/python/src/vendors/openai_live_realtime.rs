//! Keep GPT-Live speech sessions separate from their reasoning backends.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_openai::live::{
    HostedReasoning, LiveDelegationPolicy, LiveReasoning, OpenAILiveProvider, OpenAiLiveConfig,
};
use std::{sync::Arc, time::Duration};

pub(super) struct OpenAILive;

#[derive(serde::Deserialize)]
struct Config {
    model: String,
    base_url: Option<String>,
    delegation: Delegation,
    delegation_policy: Option<Policy>,
    turn_gap_ms: u64,
    close_timeout_s: f64,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Delegation {
    Hosted(Hosted),
    Integrator(Empty),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Clone, serde::Deserialize)]
struct Hosted {
    model: String,
    instructions: Option<String>,
    reasoning_effort: Option<String>,
    max_output_tokens: Option<u64>,
    service_tier: Option<String>,
    parallel_tool_calls: Option<bool>,
    extra: roomkit::model::Metadata,
}

impl From<Hosted> for HostedReasoning {
    fn from(o: Hosted) -> Self {
        Self {
            model: o.model,
            instructions: o.instructions,
            reasoning_effort: o.reasoning_effort,
            max_output_tokens: o.max_output_tokens,
            service_tier: o.service_tier,
            parallel_tool_calls: o.parallel_tool_calls,
            extra: o.extra,
        }
    }
}

#[derive(Clone, serde::Deserialize)]
struct Policy {
    backend_tools: Option<Vec<String>>,
    delegate_when: Vec<String>,
    do_not_delegate_when: Vec<String>,
    guidance: Option<String>,
}

impl From<Policy> for LiveDelegationPolicy {
    fn from(p: Policy) -> Self {
        Self {
            backend_tools: p.backend_tools,
            delegate_when: p.delegate_when,
            do_not_delegate_when: p.do_not_delegate_when,
            guidance: p.guidance,
        }
    }
}

impl RealtimeVendor for OpenAILive {
    type Provider = OpenAILiveProvider;
    const NAME: &'static str = "openai_live";

    fn signaling(provider: Arc<Self::Provider>) -> Option<crate::realtime::Signaling> {
        Some(Arc::new(move |offer, options| {
            let provider = Arc::clone(&provider);
            Box::pin(async move { provider.negotiate_webrtc(&offer, &options).await })
        }))
    }
    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid GPT-Live configuration")?;
        let key = keys.remove("api_key").flatten().unwrap_or_default();
        if key.trim().is_empty() {
            return Err("GPT-Live requires an API key".into());
        }
        match options.delegation {
            Delegation::Hosted(ref h) => {
                options.factory(OpenAiLiveConfig::hosted(key, h.clone().into()))
            }
            Delegation::Integrator(_) => options.factory(OpenAiLiveConfig::integrator(key)),
        }
    }
}

impl Config {
    fn factory<R>(
        &self,
        mut config: OpenAiLiveConfig<R>,
    ) -> Result<Factory<OpenAILiveProvider>, String>
    where
        R: Into<LiveReasoning> + Clone + Send + Sync + 'static,
    {
        config.model.clone_from(&self.model);
        if let Some(url) = &self.base_url {
            config.base_url.clone_from(url);
        }
        config.turn_gap = Duration::from_millis(self.turn_gap_ms);
        config.close_timeout = Duration::try_from_secs_f64(self.close_timeout_s)
            .map_err(|_| "invalid GPT-Live close timeout")?;
        config.delegation_policy = self.delegation_policy.clone().map(Into::into);
        Ok(Box::new(move || {
            Ok(Arc::new(OpenAILiveProvider::new(config.clone())?))
        }))
    }
}
