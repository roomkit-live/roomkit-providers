//! Check the public agent API without an account.
use roomkit_providers_elevenlabs::{ElevenLabsRealtimeConfig, ElevenLabsRealtimeProvider};
use roomkit_realtime::RealtimeVoiceProvider;

#[test]
fn a_configured_agent_keeps_its_settings_throughout_a_call() {
    let config = ElevenLabsRealtimeConfig::new("local", "agent");
    let agent = ElevenLabsRealtimeProvider::new(config).expect("valid agent");
    assert!(!agent.supports_mid_session_reconfigure());
    assert!(agent.supports_tools());
    assert!(
        ElevenLabsRealtimeProvider::available_voices()
            .iter()
            .any(|v| v.id == "EXAVITQu4vr4xnSDxMaL")
    );
}

#[test]
fn reject_missing_agent_and_invalid_deadlines() {
    let mut config = ElevenLabsRealtimeConfig::new("local", "");
    assert!(ElevenLabsRealtimeProvider::new(config.clone()).is_err());
    config.agent_id = "agent".into();
    config.tool_timeout_s = Some(f64::INFINITY);
    assert!(ElevenLabsRealtimeProvider::new(config).is_err());
}
