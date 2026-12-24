//! Owned inputs for the runtime loaded from a Python installation.
//!
//! Even constructing the Rust wrapper's default settings can pull its static
//! C++ archive into a wheel. Only the linked backend uses that wrapper.
//! These are ordinary Rust values. The ABI remains defined by sherpa-onnx-sys.
use std::collections::HashMap;

#[derive(Default, Debug)]
/// Paths resolved by a local speech model.
pub struct Assets {
    pub(crate) model: Option<String>,
    pub(crate) tokens: Option<String>,
    pub(crate) voices: Option<String>,
    pub(crate) lexicon: Option<String>,
    pub(crate) lang: Option<String>,
    pub(crate) data_dir: Option<String>,
}

/// Files for a Pocket export.
#[derive(Default, Debug)]
pub struct OfflineTtsPocketModelConfig {
    /// Main language model.
    pub lm_main: Option<String>,
    /// Flow model.
    pub lm_flow: Option<String>,
    /// Audio decoder.
    pub decoder: Option<String>,
    /// Reference encoder.
    pub encoder: Option<String>,
    /// Text conditioner.
    pub text_conditioner: Option<String>,
    /// Token vocabulary.
    pub vocab_json: Option<String>,
    /// Token scores.
    pub token_scores_json: Option<String>,
    /// Maximum number of prepared voices in the cache.
    pub voice_embedding_cache_capacity: i32,
}

/// One installed synthesis model.
#[derive(Default, Debug)]
pub struct OfflineTtsModelConfig {
    /// Vits files, if selected.
    pub vits: Assets,
    /// Kokoro files, if selected.
    pub kokoro: Assets,
    /// Kitten files, if selected.
    pub kitten: Assets,
    /// Pocket files, if selected.
    pub pocket: OfflineTtsPocketModelConfig,
    /// Inference thread count.
    pub num_threads: i32,
    /// Execution provider.
    pub provider: Option<String>,
}

/// Options for a single phrase.
#[derive(Debug)]
pub struct GenerationConfig {
    /// Speaker table index.
    pub sid: i32,
    /// Speaking rate relative to the model default.
    pub speed: f32,
    /// Prepared speaker reference.
    pub reference_audio: Option<Vec<f32>>,
    /// Sampling rate of the speaker reference.
    pub reference_sample_rate: i32,
    /// Model-specific settings.
    pub extra: Option<HashMap<String, serde_json::Value>>,
}

impl Default for GenerationConfig {
    fn default() -> Self {
        Self {
            sid: 0,
            speed: 1.,
            reference_audio: None,
            reference_sample_rate: 0,
            extra: None,
        }
    }
}
