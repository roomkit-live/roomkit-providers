//! Public Voice Agent options work independently of the transcription client.
use roomkit_providers_deepgram::{DeepgramAgentConfig, DeepgramAgentProvider};
use roomkit_realtime::RealtimeVoiceProvider;
use serde_json::json;

#[test]
fn agent_uses_the_selected_reasoning_model_and_offline_aura_voices() {
    let mut config = DeepgramAgentConfig::new("local");
    config.think_model = "custom".into();
    let agent = DeepgramAgentProvider::new(config).expect("valid agent");
    assert_eq!(agent.model_name(), "custom");
    assert!(agent.supports_mid_session_reconfigure());
    assert!(
        DeepgramAgentProvider::available_voices()
            .iter()
            .any(|v| v.id == "aura-2-thalia-en")
    );
}

#[test]
fn refuse_an_incomplete_speech_provider_without_connecting() {
    let mut config = DeepgramAgentConfig::new("local");
    config.speak_provider = Some(json!({"model":"voice"}));
    assert!(DeepgramAgentProvider::new(config).is_err());
}
