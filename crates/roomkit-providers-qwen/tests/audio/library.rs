//! Cloned voices against a local service.
use crate::support::{KEY, https};
use roomkit::{
    model::AudioContent,
    voice::{DesignVoiceOptions, VoiceLibrary, VoiceLibraryAudio},
};
use roomkit_ai::ProviderError;
use roomkit_providers_qwen::{
    QwenAudioError, QwenAudioInputError, QwenVoiceLibrary, QwenVoiceLibraryConfig,
};
use serde_json::{Value, json};

const PATH: &str = "/api/v1/services/audio/tts/customization";
const VOICE: &str = "qwen-audio-4-live-anna-0f1e";
const WAV: &[u8] = b"RIFF\0\0\0\0WAVE";

fn library(url: &str, set: impl FnOnce(&mut QwenVoiceLibraryConfig)) -> QwenVoiceLibrary {
    let mut config = QwenVoiceLibraryConfig::new(KEY);
    config.base_url = Some(url.to_owned());
    config.target_model = "qwen-audio-4-live".into();
    config.consent_established = true;
    set(&mut config);
    QwenVoiceLibrary::new(&config).unwrap()
}

fn named(name: &str) -> DesignVoiceOptions {
    DesignVoiceOptions {
        name: Some(name.into()),
        ..DesignVoiceOptions::default()
    }
}

fn status(status: &str) -> Value {
    json!({"output": {"status": status, "target_model": "qwen-audio-4-live"}})
}

fn created() -> Value {
    json!({"output": {"voice_id": VOICE}, "request_id": "1"})
}

#[tokio::test]
async fn a_recording_becomes_a_voice_after_its_review() {
    let replies = vec![
        (200, created()),
        (200, status("DEPLOYING")),
        (200, status("OK")),
    ];
    let (url, requests) = https(PATH, replies).await;
    let library = library(&url, |_| {});
    assert!(library.supports_replication() && !library.supports_design());
    let consent = VoiceLibraryAudio::Bytes(b"private consent");
    let voice = library
        .replicate_voice(VoiceLibraryAudio::Bytes(WAV), consent, named("anna"))
        .await
        .unwrap();
    assert!(voice.stored);
    assert_eq!(voice.voice.id, VOICE);
    assert_eq!(voice.voice.name.as_deref(), Some("anna"));
    assert_eq!(voice.voice.attributes["status"], "OK");
    assert_eq!(voice.voice.attributes["model"], "qwen-audio-4-live");
    let requests = requests.lock().unwrap();
    assert_eq!(
        requests[0],
        json!({"model": "voice-enrollment", "input": {
            "action": "create_voice",
            "target_model": "qwen-audio-4-live",
            "prefix": "anna",
            "audio": "data:audio/wav;base64,UklGRgAAAABXQVZF",
        }})
    );
    assert_eq!(
        requests[1],
        json!({"model": "voice-enrollment",
            "input": {"action": "query_voice", "voice_id": VOICE}})
    );
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn a_review_can_reject_or_outlast_the_wait() {
    let replies = vec![
        (200, created()),
        (200, status("UNDEPLOYED")),
        (200, created()),
        (500, json!({"code": "InternalError"})),
    ];
    let (url, _) = https(PATH, replies).await;
    let library = library(&url, |config| config.ready_timeout_s = 0.);
    let clone = || {
        library.replicate_voice(
            VoiceLibraryAudio::Bytes(b"ID3"),
            VoiceLibraryAudio::Bytes(b""),
            DesignVoiceOptions::default(),
        )
    };
    let error = clone().await.unwrap_err();
    assert_eq!(QwenAudioError::of(&error).unwrap().code, "VoiceRejected");
    // The voice exists: its ID is worth more than the failed look at it.
    let voice = clone().await.unwrap();
    assert_eq!(voice.voice.id, VOICE);
    assert_eq!(voice.voice.attributes["status"], "DEPLOYING");
}

#[tokio::test]
async fn cloning_is_refused_before_a_request() {
    let nowhere = "http://127.0.0.1:9";
    let consent = VoiceLibraryAudio::Bytes(b"consent");
    let undeclared = library(nowhere, |config| config.consent_established = false);
    let error = undeclared
        .replicate_voice(VoiceLibraryAudio::Bytes(WAV), consent, named("anna"))
        .await
        .unwrap_err();
    assert!(error.is::<QwenAudioInputError>());
    assert!(error.to_string().contains("consent_established"));

    let library = library(nowhere, |_| {});
    let remote = AudioContent::new("https://files.example/anna.wav").unwrap();
    let large = [WAV, &vec![0; 7_600_000]].concat();
    let wav = VoiceLibraryAudio::Bytes(WAV);
    let unstored = DesignVoiceOptions {
        store: false,
        ..named("anna")
    };
    for (sample, options) in [
        (VoiceLibraryAudio::Bytes(b"text"), named("anna")),
        (VoiceLibraryAudio::Bytes(&large), named("anna")),
        (VoiceLibraryAudio::Content(&remote), named("anna")),
        (wav, named("")),
        (wav, named("Anna Paula")),
        (wav, named("annapaula12")),
        (wav, unstored),
    ] {
        let error = library.replicate_voice(sample, consent, options).await;
        assert!(error.unwrap_err().is::<QwenAudioInputError>());
    }
    assert!(
        library
            .design_voice("A warm voice", named("anna"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn voices_are_found_and_deleted_once() {
    let refusal = |code: &str| json!({"code": code, "message": "private"});
    let replies = vec![
        (200, status("OK")),
        (400, refusal("BadRequest.ResourceNotExist")),
        (200, json!({"output": {}})),
        (400, refusal("BadRequest.VoiceNotFound")),
        (401, refusal("InvalidApiKey")),
    ];
    let (url, requests) = https(PATH, replies).await;
    let library = library(&url, |_| {});
    let found = library.get_voice(VOICE).await.unwrap().unwrap();
    assert_eq!(found.voice.attributes["status"], "OK");
    assert!(library.get_voice("gone").await.unwrap().is_none());
    library.delete_voice(VOICE).await.unwrap();
    library.delete_voice(VOICE).await.unwrap();
    let error = library.delete_voice(VOICE).await.unwrap_err();
    assert!(!error.to_string().contains("private"));
    let error = error.downcast::<ProviderError>().unwrap();
    assert_eq!((error.status_code, error.retryable), (Some(401), false));
    assert_eq!(
        requests.lock().unwrap()[2],
        json!({"model": "voice-enrollment",
            "input": {"action": "delete_voice", "voice_id": VOICE}})
    );
}

#[test]
fn settings_are_checked_before_a_request() {
    let refused: [fn(&mut QwenVoiceLibraryConfig); 5] = [
        |c| c.api_key.clear(),
        |c| c.region = "x/y".into(),
        |c| c.target_model.clear(),
        |c| c.ready_timeout_s = -1.,
        |c| c.timeout_s = 0.,
    ];
    for (index, set) in refused.iter().enumerate() {
        let mut config = QwenVoiceLibraryConfig::new(KEY);
        set(&mut config);
        assert!(QwenVoiceLibrary::new(&config).is_err(), "{index}");
        assert!(!format!("{config:?}").contains(KEY));
    }
}
