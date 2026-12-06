//! Print the SDK's model-side first-token latency independently of speaker playback.
use roomkit::telemetry::{
    Attr, EndSpanOptions, RecordMetricOptions, SpanKind, StartSpanOptions, TelemetryProvider,
};
use serde_json::Value;

pub(crate) struct ModelLatency;

impl TelemetryProvider for ModelLatency {
    fn name(&self) -> &'static str {
        "voice_profile"
    }

    fn start_span(&self, _: SpanKind, _: &str, _: StartSpanOptions) -> String {
        String::new()
    }

    fn end_span(&self, _: &str, _: EndSpanOptions) {}

    fn set_attribute(&self, _: &str, _: &str, _: Value) {}

    fn record_metric(&self, name: &str, value: f64, options: RecordMetricOptions) {
        if name == "roomkit.llm.ttfb_ms" {
            tracing::debug!(target: super::TARGET,
                model = options.attributes.get(Attr::MODEL).and_then(serde_json::Value::as_str),
                generation = roomkit::current_turn_id().as_deref(),
                request_to_first_token_ms = %format_args!("{value:.0}"),
                "Model first token");
        }
    }
}
