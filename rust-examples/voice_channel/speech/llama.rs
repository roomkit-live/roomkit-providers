//! Recognition and speech can each use a different llama-server.
use roomkit::{
    ChannelError,
    voice::{SttProvider, TtsProvider},
};
use roomkit_providers_llamacpp::{LlamaCppSttProvider, LlamaCppTtsProvider};
use std::{env, fs, io::Read, path::PathBuf, sync::Arc};

pub(super) fn recognizer() -> Result<Arc<dyn SttProvider>, ChannelError> {
    let base = env::var("STT_BASE_URL")
        .map_err(|_| "set STT_BASE_URL to the llama-server API base including /v1")?;
    let model = env::var("STT_MODEL")
        .map_err(|_| "set STT_MODEL to the realtime transcription model alias")?;
    let stt = LlamaCppSttProvider::new(&base, &model)?;
    println!("STT | llama.cpp realtime | {model}");
    Ok(Arc::new(stt))
}

pub(super) fn synthesizer() -> Result<Arc<dyn TtsProvider>, ChannelError> {
    let base = env::var("TTS_BASE_URL")
        .map_err(|_| "set TTS_BASE_URL to the llama-server API base including /v1")?;
    let model = env::var("TTS_MODEL").map_err(|_| "set TTS_MODEL to the speech model alias")?;
    let mut tts = LlamaCppTtsProvider::new(&base, &model)?;
    if let Some(wav) = env::var_os("TTS_REFERENCE_WAV").map(PathBuf::from) {
        let mut bytes = Vec::new();
        fs::File::open(&wav)?
            .take(12 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        let mut transcript = String::new();
        fs::File::open(wav.with_extension("txt"))
            .map_err(|e| format!("cannot open the speaker reference's companion .txt: {e}"))?
            .take(65537)
            .read_to_string(&mut transcript)?;
        if transcript.len() > 65536 {
            return Err("speaker reference transcript exceeds 64 KiB".into());
        }
        tts = tts.with_speaker_reference(&bytes, &transcript)?;
        println!(
            "TTS | llama.cpp HTTP | {model} | speaker reference {}",
            wav.display()
        );
    } else {
        println!("TTS | llama.cpp HTTP | {model}");
    }
    Ok(Arc::new(tts))
}
