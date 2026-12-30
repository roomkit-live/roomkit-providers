use super::{
    GeminiSTTConfig, GeminiTranscribeConfig, GeminiTranscribeProvider, Result, Transcript,
};
use futures_util::{SinkExt, StreamExt, stream};
use roomkit::voice::{AudioChunk, SttProvider};
use serde_json::json;
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
};

#[expect(
    clippy::result_large_err,
    clippy::unnecessary_wraps,
    reason = "tungstenite fixes the handshake callback's response type"
)]
fn check_token(req: &Request, res: Response) -> std::result::Result<Response, ErrorResponse> {
    assert!(
        req.uri()
            .path()
            .ends_with(".BidiGenerateContentConstrained")
    );
    assert_eq!(req.headers()["authorization"], "Token auth_tokens/offline");
    assert!(!req.headers().contains_key("x-goog-api-key"));
    Ok(res)
}

#[tokio::test]
async fn a_short_lived_token_opens_the_recognizer() -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut cfg = GeminiTranscribeConfig::new("auth_tokens/offline");
    let path = reqwest::Url::parse(&cfg.base_url)?.path().to_owned();
    cfg.base_url = format!("ws://{}{path}", listener.local_addr()?);
    let provider = GeminiTranscribeProvider::new(cfg)?;
    let peer = async {
        let (tcp, _) = listener.accept().await?;
        let mut ws = tokio_tungstenite::accept_hdr_async(tcp, check_token).await?;
        // The setup, the audio, then the end of the microphone.
        for _ in 0..3 {
            ws.next().await.ok_or("the recognizer left early")??;
            ws.send(Message::text(r#"{"setupComplete":{}}"#)).await?;
        }
        let heard =
            json!({"serverContent":{"inputTranscription":{"text":"Bonjour"},"turnComplete":true}});
        ws.send(Message::text(heard.to_string())).await?;
        Ok(ws)
    };
    let audio = stream::iter([Ok(AudioChunk::new(vec![1, 0].into()))]).boxed();
    let words = provider.transcribe_stream(audio, None).collect::<Vec<_>>();
    let (served, words): (Result<_>, _) = tokio::join!(peer, words);
    served?;
    let words = words.into_iter().collect::<Result<Vec<_>>>()?;
    assert_eq!(words.len(), 1);
    assert_eq!(words.first().map(|w| w.text.as_str()), Some("Bonjour"));
    Ok(())
}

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
