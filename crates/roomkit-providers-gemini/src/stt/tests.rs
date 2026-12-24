use super::{GeminiSTTConfig, Result, Transcript};
use serde_json::json;

#[test]
fn dedicated_recognition_sends_audio_only() -> Result<()> {
    let mut cfg = GeminiSTTConfig::new("fixture");
    cfg.model = "gemini-transcribe-1".into();
    cfg.language = Some("fr".into());
    cfg.check()?;
    let request = cfg.request(&json!({"type":"audio"}));
    assert_eq!(request["input"], json!([{"type":"audio"}]));
    let settings = &request["generation_config"]["transcription_config"];
    assert_eq!(settings["language_codes"], json!(["fr"]));
    assert_eq!(settings["mode"]["diarization_mode"], "speaker");
    cfg.mode = "smart".into();
    assert!(cfg.check().is_err());
    cfg.diarize = false;
    cfg.word_timestamps = false;
    cfg.check()?;
    let smart = cfg.request(&json!({}));
    assert_eq!(
        smart["generation_config"]["transcription_config"]["mode"],
        "smart"
    );
    Ok(())
}

#[test]
fn annotations_preserve_speaker_offsets() -> Result<()> {
    let response = json!({"steps":[{"content":[{"annotations":[
        {"type":"word_info","speaker":"X","text":"Hello","start_offset":"0.1s","end_offset":"0.6s"},
        {"type":"word_info","speaker":"Y","text":"Hi","start_offset":"1.2s","end_offset":"1.5s"}
    ]}]}]});
    let transcript = Transcript::parse(&response, true, Some("en"))?;
    assert_eq!(transcript.plain_text(), "Hello Hi");
    let turns = transcript.speaker_segments();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns.first().and_then(|s| s.start_ms), Some(100));
    assert_eq!(turns.last().and_then(|s| s.end_ms), Some(1500));
    assert_eq!(turns.last().and_then(|s| s.speaker.as_deref()), Some("2"));
    Ok(())
}

#[test]
fn silence_is_distinct_from_an_unfinished_interaction() -> Result<()> {
    let silent = Transcript::parse(&json!({"status":"completed","output_text":""}), true, None)?;
    assert!(silent.segments.is_empty());
    assert!(Transcript::parse(&json!({"status":"failed"}), true, None).is_err());
    assert!(
        Transcript::parse(
            &json!({"outputs":[{"annotations":[
                {"type":"word_info","text":"word","start_offset":"NaN","end_offset":"0.5s"}
            ]}]}),
            true,
            None
        )
        .is_err()
    );
    Ok(())
}
