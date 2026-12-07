//! Local CPU inference for Pipecat Smart Turn v3.2.
mod features;
use features::Features;
use ort::{session::Session, value::Tensor};
use roomkit::{
    ChannelError,
    voice::pipeline::{TurnContext, TurnDecision, TurnDetector},
};
// Link the same native ONNX Runtime that Sherpa uses.
use sherpa_onnx_sys as _;
use std::{
    fmt,
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

/// In-process Smart Turn settings. The CPU model is loaded during warmup.
#[derive(Debug, Clone)]
pub struct SmartTurnConfig {
    /// Path to the CPU ONNX export.
    pub model_path: PathBuf,
    /// Minimum completion probability.
    pub threshold: f64,
    /// ONNX CPU worker threads.
    pub num_threads: usize,
    /// Whether an endpoint without audio completes the turn.
    pub fallback_on_no_audio: bool,
    /// Consecutive inference failures before an utterance is held.
    pub max_consecutive_failures: usize,
}
impl SmartTurnConfig {
    /// Configure the published v3.2 CPU model with RoomKit defaults.
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            threshold: 0.5,
            num_threads: 1,
            fallback_on_no_audio: true,
            max_consecutive_failures: 3,
        }
    }
    fn decision(&self, probability: f64) -> TurnDecision {
        let complete = probability >= self.threshold;
        TurnDecision {
            confidence: if complete {
                probability
            } else {
                1.0 - probability
            },
            reason: Some(format!(
                "smart-turn prob={probability:.3} threshold={}",
                self.threshold
            )),
            ..TurnDecision::new(complete)
        }
    }
}

/// An audio-native detector, shared across sessions; each evaluation receives its own PCM.
pub struct SmartTurnDetector {
    config: SmartTurnConfig,
    features: Features,
    state: Mutex<Runtime>,
}
#[derive(Default)]
struct Runtime {
    session: Option<Session>,
    failures: usize,
}

impl fmt::Debug for SmartTurnDetector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmartTurnDetector")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl SmartTurnDetector {
    /// Create a detector; call warmup to check the export before taking input.
    ///
    /// # Errors
    /// Model path, threshold, or worker settings are invalid.
    pub fn new(config: SmartTurnConfig) -> Result<Self, ChannelError> {
        if config.model_path.as_os_str().is_empty()
            || !(0.0..=1.0).contains(&config.threshold)
            || config.num_threads == 0
            || config.max_consecutive_failures == 0
        {
            return Err("Smart Turn needs a model path, a probability threshold and positive thread and failure counts".into());
        }
        Ok(Self {
            config,
            features: Features::new(),
            state: Mutex::default(),
        })
    }

    fn session<'s>(&self, runtime: &'s mut Runtime) -> Result<&'s mut Session, ChannelError> {
        if runtime.session.is_none() {
            let environment = roomkit_providers_ort::environment()?;
            let session = Session::builder(&environment)?
                .with_intra_threads(self.config.num_threads)
                .map_err(|e| e.to_string())?
                .with_inter_threads(1)
                .map_err(|e| e.to_string())?
                .commit_from_file(&self.config.model_path)?;
            runtime.session = Some(session);
        }
        runtime
            .session
            .as_mut()
            .ok_or_else(|| "Smart Turn model is unavailable".into())
    }

    fn probability(
        &self,
        context: &TurnContext,
        pcm: &[u8],
        runtime: &mut Runtime,
    ) -> Result<f64, ChannelError> {
        let features = self.features.extract(pcm, context.audio_sample_rate)?;
        let session = self.session(runtime)?;
        let input = Tensor::from_array(([1, 80, 800], features))?;
        let outputs = session.run(ort::inputs!["input_features"=>input])?;
        let out = outputs
            .get("logits")
            .ok_or("Smart Turn export must return logits")?;
        let (_, values) = out.try_extract_tensor::<f32>()?;
        let &[prob] = values else {
            return Err("expected a single Smart Turn probability".into());
        };
        if !(0.0..=1.0).contains(&prob) {
            return Err("invalid Smart Turn probability".into());
        }
        Ok(f64::from(prob))
    }
}
impl TurnDetector for SmartTurnDetector {
    fn name(&self) -> &'static str {
        "SmartTurnDetector"
    }
    fn warmup(&self) -> Result<(), ChannelError> {
        self.session(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))?;
        Ok(())
    }
    fn evaluate(&self, context: &TurnContext) -> Result<TurnDecision, ChannelError> {
        let Some(pcm) = context.audio_bytes.as_ref().filter(|b| !b.is_empty()) else {
            return Ok(TurnDecision {
                confidence: 0.0,
                reason: Some("no audio available".into()),
                ..TurnDecision::new(self.config.fallback_on_no_audio)
            });
        };
        let mut runtime = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match self.probability(context, pcm, &mut runtime) {
            Ok(prob) => {
                runtime.failures = 0;
                Ok(self.config.decision(prob))
            }
            Err(error) => {
                runtime.failures = runtime.failures.saturating_add(1);
                let open = runtime.failures < self.config.max_consecutive_failures;
                tracing::warn!(%error, fail_open = open, "Smart Turn inference failed");
                Ok(TurnDecision {
                    confidence: if open { 0.1 } else { 0.0 },
                    reason: Some(format!("inference error: {error}")),
                    ..TurnDecision::new(open)
                })
            }
        }
    }
    fn close(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = Runtime::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_probabilities_apply_directly_at_the_configured_threshold() {
        let config = SmartTurnConfig::new("unused.onnx");
        for (probability, complete, confidence) in
            [(0.2, false, 0.8), (0.5, true, 0.5), (0.8, true, 0.8)]
        {
            let decision = config.decision(probability);
            assert_eq!(decision.is_complete, complete);
            assert!((decision.confidence - confidence).abs() < 1e-6);
        }
    }

    #[test]
    fn missing_audio_and_repeated_errors_follow_the_configured_policy() -> Result<(), ChannelError>
    {
        let det = SmartTurnDetector::new(SmartTurnConfig::new("unused.onnx"))?;
        let mut context = TurnContext::default();
        assert!(det.evaluate(&context)?.is_complete);
        context.audio_bytes = Some(vec![0].into());
        assert!(det.evaluate(&context)?.is_complete);
        assert!(det.evaluate(&context)?.is_complete);
        assert!(!det.evaluate(&context)?.is_complete);
        Ok(())
    }
}
