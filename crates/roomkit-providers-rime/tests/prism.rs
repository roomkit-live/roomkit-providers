//! Public Prism settings are separate from the text and speech products.
use roomkit_providers_rime::{RimeRealtimeConfig, RimeRealtimeProvider};
use roomkit_realtime::RealtimeVoiceProvider;
#[test]
fn prism_checks_fixed_turn_settings_before_opening_a_connection() {
    let mut config = RimeRealtimeConfig::new("local-placeholder");
    assert!(!format!("{config:?}").contains("local-placeholder"));
    let provider = RimeRealtimeProvider::new(config.clone()).expect("valid defaults");
    assert_eq!(provider.model_name(), "prism");
    assert!(provider.supports_tools() && provider.supports_mid_session_reconfigure());
    assert_eq!(RimeRealtimeProvider::available_voices().len(), 4);
    config.end_of_turn_timeout_ms = 999;
    assert!(RimeRealtimeProvider::new(config).is_err());
}
