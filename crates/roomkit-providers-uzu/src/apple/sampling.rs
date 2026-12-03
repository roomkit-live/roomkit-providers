//! Native sampling controls for an individual RoomKit generation.

use roomkit_ai::{AiContext, ProviderError};
use serde::Deserialize;
use uzu::types::{
    basic::{SamplingMethod, SamplingSeed},
    session::chat::ChatReplyConfig,
};

use crate::error;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Sampling {
    top_k: Option<u32>,
    top_p: Option<f64>,
    min_p: Option<f64>,
    repetition_penalty: Option<f64>,
    suffix_repetition_length: Option<u32>,
    seed: Option<i64>,
}

pub(super) fn settings(context: &AiContext) -> Result<ChatReplyConfig, ProviderError> {
    let options: Sampling = match context.metadata.get("uzu_sampling") {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| error(format!("Invalid uzu_sampling: {e}")))?,
        None => Sampling::default(),
    };
    if !context.temperature.is_finite() || context.temperature < 0.0 {
        return Err(error("temperature must be finite and nonnegative"));
    }
    if options.top_k == Some(0) {
        return Err(error("top_k must be positive"));
    }
    if options.top_p.is_some_and(|p| !(0.0 < p && p <= 1.0)) {
        return Err(error("top_p must be greater than zero and at most one"));
    }
    if options.min_p.is_some_and(|p| !(0.0..=1.0).contains(&p)) {
        return Err(error("min_p must be between zero and one"));
    }
    if options
        .repetition_penalty
        .is_some_and(|p| !p.is_finite() || p <= 0.0)
    {
        return Err(error("repetition_penalty must be finite and positive"));
    }
    if options.suffix_repetition_length == Some(0) {
        return Err(error("suffix_repetition_length must be positive"));
    }
    let method = if context.temperature == 0.0 {
        SamplingMethod::Greedy {}
    } else {
        SamplingMethod::Stochastic {
            temperature: Some(context.temperature),
            top_k: options.top_k.map(i64::from),
            top_p: options.top_p,
            min_p: options.min_p,
            repetition_penalty: options.repetition_penalty,
            suffix_repetition_length: options
                .suffix_repetition_length
                .map(i64::from)
                .or(options.repetition_penalty.map(|_| 64)),
        }
    };
    let mut config = ChatReplyConfig::default().with_sampling_method(method);
    if let Some(seed) = options.seed {
        config.sampling_seed = SamplingSeed::Custom { seed };
    }
    Ok(config)
}
