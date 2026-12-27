//! Self-hosted endpoints and available voice embeddings.
use roomkit_providers_personaplex::{PersonaPlexConfig, PersonaPlexRealtimeProvider};
use roomkit_realtime::RealtimeVoiceProvider;
#[test]
fn catalog_includes_the_default_and_http_is_local_only() {
    let config = PersonaPlexConfig::default();
    let provider = PersonaPlexRealtimeProvider::new(config.clone()).expect("valid defaults");
    assert!(!provider.supports_tools());
    assert!(!provider.supports_mid_session_reconfigure());
    let voices = PersonaPlexRealtimeProvider::available_voices();
    assert_eq!(voices.len(), 18);
    assert!(
        voices
            .iter()
            .any(|voice| voice.id == config.default_voice_prompt)
    );
    assert!(
        PersonaPlexRealtimeProvider::new(PersonaPlexConfig {
            server_url: "ws://example.org/api/chat".into(),
            ..config
        })
        .is_err()
    );
}
