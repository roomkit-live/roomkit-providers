//! The microphone and the local recognizer that waits for a phrase on it.
use super::conversation::Assistant;
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, CaptureOptions, VoiceBackend, WakeWordListener, WakeWordListenerOptions,
    },
};
use roomkit_providers_local_audio::{LocalAudioBackend, LocalAudioOptions, LocalMicSource};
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
    pub(super) fn new(audio: &LocalAudioOptions, phrases: &[String]) -> Result<Self, ChannelError> {
        let microphone = Arc::new(LocalMicSource::new(
            CaptureOptions {
                sample_rate: setting("AUDIO_INPUT_RATE", 48_000)?,
                ..CaptureOptions::default()
            },
            audio.input_device.clone(),
        )?);
        let detector = SherpaOnnxWakeWordDetector::kroko_fr(
            kroko_directory()?,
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
            () = self.keep_open() => Ok(()),
            stopped = stop => Ok(stopped??),
        };
        self.microphone.close();
        result
    }

    /// Reopen the microphone when it stops, as it may when another application
    /// changes its rate: a listener that runs all day would stay deaf.
    async fn keep_open(&self) {
        let mut available = true;
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let microphone = Arc::clone(&self.microphone);
            let started = tokio::task::spawn_blocking(move || microphone.start()).await;
            let error = match started {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(error.to_string()),
            };
            if let Some(error) = error.as_ref().filter(|_| available) {
                eprintln!("The microphone stopped, trying again: {error}");
            }
            available = error.is_none();
        }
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

fn kroko_directory() -> Result<PathBuf, ChannelError> {
    const ID: &str = "zipformer-fr-kroko-2025-08-06";
    if let Some(directory) = env::var_os("SHERPA_STT_MODEL_DIR") {
        return Ok(directory.into());
    }
    let cache = env::var_os("ROOMKIT_MODELS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
                .map(|cache| cache.join("roomkit/models"))
        })
        .ok_or("set ROOMKIT_MODELS_DIR to the RoomKit model cache")?;
    let directory = cache.join(ID).join(format!("sherpa-onnx-streaming-{ID}"));
    if directory.is_dir() {
        return Ok(directory);
    }
    Err(format!(
        "missing model at {}: install with python -m roomkit.local_models download {ID}",
        directory.display()
    )
    .into())
}
