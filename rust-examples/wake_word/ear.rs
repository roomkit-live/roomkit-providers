//! The microphone and the local recognizer that waits for a phrase on it.
use super::conversation::Assistant;
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, CaptureOptions, VoiceBackend, WakeWordListener, WakeWordListenerOptions,
    },
};
use roomkit_providers_local_audio::{LocalAudioBackend, LocalAudioOptions, LocalMicSource};
use roomkit_providers_local_models::{
    download_local_model, find_local_model, is_downloaded, local_model_config,
};
use roomkit_providers_sherpa_onnx::{SherpaOnnxWakeWordConfig, SherpaOnnxWakeWordDetector};
use std::{env, path::PathBuf, sync::Arc, time::Duration};

/// Ends when the user presses Ctrl-C.
pub(super) type CtrlC = tokio::task::JoinHandle<std::io::Result<()>>;

pub(super) struct Ear {
    microphone: Arc<LocalMicSource>,
    listener: WakeWordListener,
    phrases: String,
}

impl Ear {
    pub(super) async fn new(
        audio: &LocalAudioOptions,
        phrases: &[String],
    ) -> Result<Self, ChannelError> {
        let microphone = Arc::new(LocalMicSource::new(
            CaptureOptions {
                sample_rate: setting("AUDIO_INPUT_RATE", 48_000)?,
                ..CaptureOptions::default()
            },
            audio.input_device.clone(),
        )?);
        let detector = SherpaOnnxWakeWordDetector::kroko_fr(
            kroko_directory().await?,
            phrases,
            &SherpaOnnxWakeWordConfig::default(),
        )?;
        let listener = WakeWordListener::new(
            Arc::<LocalMicSource>::clone(&microphone),
            Arc::new(detector),
            WakeWordListenerOptions::default(),
        );
        Ok(Self {
            microphone,
            listener,
            phrases: phrases.join("\" or \""),
        })
    }

    /// The call's audio: this microphone, shared, and the speakers.
    pub(super) fn transport(
        &self,
        audio: LocalAudioOptions,
    ) -> Result<Arc<dyn VoiceBackend>, ChannelError> {
        Ok(Arc::new(LocalAudioBackend::with_capture_source(
            audio,
            Arc::<LocalMicSource>::clone(&self.microphone),
        )?))
    }

    /// Alternate between the local recognizer and a call, until Ctrl-C.
    pub(super) async fn serve(
        &self,
        assistant: &Assistant,
        stop: &mut CtrlC,
    ) -> Result<(), ChannelError> {
        let quiet = Duration::from_secs(setting("QUIET_SECONDS", 30)?);
        self.microphone.start()?;
        let result = tokio::select! {
            result = self.answer(assistant, quiet) => result,
            stopped = stop => Ok(stopped??),
        };
        self.microphone.close();
        result
    }

    async fn answer(&self, assistant: &Assistant, quiet: Duration) -> Result<(), ChannelError> {
        loop {
            println!(
                "\nListening locally. Say \"{}\". Press Ctrl-C to quit.",
                self.phrases
            );
            let wake = self.listener.listen().await?;
            println!("Heard \"{}\". Calling GPT-Live.", wake.phrase);
            match assistant.converse(&wake, quiet).await {
                Ok(ending) => println!("{ending}"),
                // A failed call must not stop the assistant from being called again.
                Err(error) => eprintln!("The call failed: {error}"),
            }
        }
    }
}

/// The phrases to wait for, from the arguments that are not flags.
pub(super) fn phrases(arguments: Vec<String>) -> Vec<String> {
    if arguments.is_empty() {
        vec!["salut marcel".into()]
    } else {
        arguments
    }
}

fn setting<T: std::str::FromStr>(name: &str, default: T) -> Result<T, ChannelError> {
    match env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{name} must be a whole number").into()),
        Err(_) => Ok(default),
    }
}

/// The French recognizer's files, downloaded the first time.
async fn kroko_directory() -> Result<PathBuf, ChannelError> {
    if let Some(directory) = env::var_os("SHERPA_STT_MODEL_DIR") {
        return Ok(directory.into());
    }
    let kroko = find_local_model("zipformer-fr-kroko-2025-08-06", None)?;
    if !is_downloaded(kroko, None)? {
        println!("Downloading {} ({} MB).", kroko.name, kroko.size_mb);
        download_local_model(kroko, None).await?;
    }
    Ok(local_model_config(&kroko.name, &kroko.kind, None)?.directory)
}
