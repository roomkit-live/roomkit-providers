//! Realtime PCM audio on the local microphone and speaker.
mod callbacks;
mod delivery;
mod device;
mod hardware;
mod media;
mod options;
mod speaker;
use delivery::Observers;
use hardware::Running;
use media::Media;
pub use options::{AudioDevice, LocalAudioOptions};
use roomkit::{
    ChannelError,
    voice::{
        AudioFrame, AudioReceivedCallback, TransportDisconnectCallback, VoiceAudio, VoiceBackend,
        VoiceCapability, VoiceConnection, VoiceFuture, VoiceSession,
    },
};
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Observes each physical speaker block, including silence, on the runtime thread.
pub type AudioPlayedCallback = Arc<dyn Fn(Arc<VoiceSession>, &AudioFrame) + Send + Sync>;
type OpenDevices = fn(&LocalAudioOptions, Arc<Observers>) -> Result<Running, ChannelError>;

/// Local system audio shared by the sessions attached to this transport.
pub struct LocalAudioBackend {
    options: LocalAudioOptions,
    observers: Arc<Observers>,
    running: Mutex<Option<Running>>,
    lifecycle: tokio::sync::Mutex<()>,
    open: OpenDevices,
}
impl fmt::Debug for LocalAudioBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalAudioBackend")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}
impl LocalAudioBackend {
    /// Configure the transport. Devices are opened when the first session starts.
    ///
    /// # Errors
    /// A requested sample rate or block duration is invalid.
    pub fn new(options: LocalAudioOptions) -> Result<Self, ChannelError> {
        options.validate()?;
        Ok(Self {
            options,
            observers: Arc::default(),
            running: Mutex::default(),
            lifecycle: tokio::sync::Mutex::new(()),
            open: hardware::open,
        })
    }
    fn media(&self) -> Option<Arc<Media>> {
        lock(&self.running).as_ref().map(|r| Arc::clone(&r.media))
    }
    /// Observe the PCM sent to the speaker. Call the returned function to unsubscribe.
    pub fn on_audio_played(&self, callback: AudioPlayedCallback) -> Box<dyn FnOnce() + Send> {
        self.observers.played.add(callback)
    }
    /// Gate microphone delivery for this participant independently of explicit mute.
    pub fn set_input_gated(&self, session: &VoiceSession, gated: bool) {
        if let Some(m) = self.media() {
            m.microphone(session, None, Some(gated));
        }
    }
}

impl VoiceBackend for LocalAudioBackend {
    fn name(&self) -> &'static str {
        "LocalAudio"
    }
    fn capabilities(&self) -> VoiceCapability {
        VoiceCapability::INTERRUPTION
    }
    fn accept<'a>(&'a self, _: &'a VoiceSession, _: VoiceConnection) -> VoiceFuture<'a> {
        Box::pin(async {
            Err("microphone capture requires a shared session; use accept_shared".into())
        })
    }
    fn accept_shared(&self, session: Arc<VoiceSession>, _: VoiceConnection) -> VoiceFuture<'_> {
        Box::pin(async move {
            let _guard = self.lifecycle.lock().await;
            if let Some(media) = self.media() {
                return media.attach(session);
            }
            let options = self.options.clone();
            let observers = Arc::clone(&self.observers);
            let open = self.open;
            let running = tokio::task::spawn_blocking(move || open(&options, observers)).await??;
            running.media.attach(session)?;
            *lock(&self.running) = Some(running);
            Ok(())
        })
    }
    fn on_audio_received(
        &self,
        callback: AudioReceivedCallback,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        Some(self.observers.audio.add(callback))
    }
    fn on_client_disconnected(
        &self,
        callback: TransportDisconnectCallback,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        Some(self.observers.disconnect.add(callback))
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let VoiceAudio::Bytes(data) = audio
                && let Some(media) = self.media()
            {
                let dropped = media.with_speaker(session, |s| s.append(&data));
                if dropped > 0 {
                    tracing::warn!(dropped, "local speaker dropped excess PCM bytes");
                }
            }
            Ok(())
        })
    }
    fn interrupt(&self, session: &VoiceSession) {
        if let Some(m) = self.media() {
            m.with_speaker(session, speaker::Speaker::interrupt);
        }
    }
    fn end_of_response(&self, session: &VoiceSession) {
        if let Some(m) = self.media() {
            m.with_speaker(session, speaker::Speaker::end);
        }
    }
    fn is_playing(&self, session: &VoiceSession) -> bool {
        self.media()
            .is_some_and(|m| m.with_speaker(session, |s| s.playing))
    }
    fn set_input_muted(&self, session: &VoiceSession, muted: bool) {
        if let Some(m) = self.media() {
            m.microphone(session, Some(muted), None);
        }
    }
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            let _guard = self.lifecycle.lock().await;
            if self.media().is_some_and(|m| m.detach(session)) {
                drop(lock(&self.running).take());
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let _guard = self.lifecycle.lock().await;
            drop(lock(&self.running).take());
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
