//! Realtime PCM audio on the local microphone and speaker.
#[cfg(feature = "webrtc-agc")]
mod agc;
#[cfg(feature = "webrtc-agc")]
pub use agc::WebRtcAgcProvider;
mod callbacks;
mod delivery;
mod device;
mod echo;
mod echo_taps;
#[cfg(feature = "webrtc-aec")]
mod webrtc;
#[cfg(feature = "webrtc-aec")]
pub use webrtc::WebRtcAecProvider;
#[cfg(test)]
mod echo_step_tests;
#[cfg(test)]
mod echo_tap_tests;
#[cfg(test)]
mod echo_tests;
mod hardware;
mod media;
mod microphone;
mod shared;
pub use microphone::LocalMicSource;
mod options;
mod speaker;
mod stream;
use delivery::Observers;
use hardware::Running;
use media::Media;
pub use options::{AudioDevice, LocalAudioOptions};
use roomkit::{
    ChannelError,
    voice::{
        AudioCaptureSource, AudioReceivedCallback, TransportDisconnectCallback, VoiceAudio,
        VoiceBackend, VoiceCapability, VoiceConnection, VoiceFuture, VoiceSession,
    },
};
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Observes physical speaker blocks, including silence, on the runtime thread.
/// If observers fall behind, playback continues and notifications can be dropped.
pub use roomkit::voice::AudioPlayedCallback;
type OpenDevices = fn(&LocalAudioOptions, Arc<Observers>) -> Result<Running, ChannelError>;

/// Local system audio shared by the sessions attached to this transport.
pub struct LocalAudioBackend {
    options: LocalAudioOptions,
    observers: Arc<Observers>,
    running: Mutex<Option<Running>>,
    lifecycle: tokio::sync::Mutex<()>,
    open: OpenDevices,
    source: Option<Arc<dyn AudioCaptureSource>>,
    /// The sessions holding `options.audio_focus`, by id.
    focused: Mutex<Vec<String>>,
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
            source: None,
            focused: Mutex::default(),
        })
    }
    /// Use an application-owned capture source and open only the speaker for sessions.
    /// Start the source before accepting a session to retain audio from before its connection.
    ///
    /// # Errors
    /// The playback options or the source's PCM16 format are unsupported.
    pub fn with_capture_source(
        mut options: LocalAudioOptions,
        source: Arc<dyn AudioCaptureSource>,
    ) -> Result<Self, ChannelError> {
        if source.sample_width() != 2 || !matches!(source.channels(), 1 | 2) {
            return Err("local audio requires a mono or stereo PCM16 capture source".into());
        }
        options.input_sample_rate = source.sample_rate();
        let mut backend = Self::new(options)?;
        backend.source = Some(source);
        backend.open = hardware::open_output;
        Ok(backend)
    }
    fn attach(
        &self,
        media: &Arc<Media>,
        session: &Arc<VoiceSession>,
    ) -> Result<Option<shared::Replay>, ChannelError> {
        let recipient = media.attach(Arc::clone(session))?;
        let Some(source) = &self.source else {
            return Ok(None);
        };
        match shared::attach(media, recipient, source.as_ref()) {
            Ok(replay) => Ok(Some(replay)),
            Err(e) => {
                media.detach(session, None);
                Err(e)
            }
        }
    }
    async fn prepare(
        &self,
        session: &Arc<VoiceSession>,
    ) -> Result<Option<shared::Replay>, ChannelError> {
        let _guard = self.lifecycle.lock().await;
        if let Some(running) = lock(&self.running).as_ref() {
            return self.attach(&running.media, session);
        }
        let options = self.options.clone();
        let observers = Arc::clone(&self.observers);
        let open = self.open;
        let running = tokio::task::spawn_blocking(move || open(&options, observers)).await??;
        let replay = self.attach(&running.media, session)?;
        *lock(&self.running) = Some(running);
        Ok(replay)
    }
    fn detach(
        &self,
        session: &VoiceSession,
        generation: Option<&Arc<std::sync::atomic::AtomicBool>>,
    ) {
        let mut running = lock(&self.running);
        if running
            .as_ref()
            .is_some_and(|r| r.media.detach(session, generation))
        {
            let detached = running.take();
            drop(running);
            drop(detached);
        }
    }
    /// Hold the focus for `session` before its capture starts (RFC §12.13).
    /// A lowering that failed fails no session: the focus says why. A request
    /// dropped before it returned holds nothing (the focus drops it). A session
    /// already holding it takes nothing more: `None`.
    async fn hold_focus(&self, session: &VoiceSession) -> Option<FocusHold<'_>> {
        let focus = self.options.audio_focus.as_ref()?;
        if lock(&self.focused).contains(&session.id) {
            return None;
        }
        focus.request(&session.id).await;
        lock(&self.focused).push(session.id.clone());
        Some(FocusHold {
            focus: Some(focus.clone()),
            focused: &self.focused,
            holder: session.id.clone(),
        })
    }
    /// Stop holding the focus for `session`, if it held it.
    async fn release_focus(&self, holder: &str) {
        let Some(focus) = &self.options.audio_focus else {
            return;
        };
        let held = {
            let mut focused = lock(&self.focused);
            let before = focused.len();
            focused.retain(|h| h != holder);
            focused.len() != before
        };
        if held {
            focus.abandon(holder).await;
        }
    }
    fn media(&self) -> Option<Arc<Media>> {
        lock(&self.running).as_ref().map(|r| Arc::clone(&r.media))
    }
    /// Observe the PCM sent to the speaker. Call the returned function to unsubscribe.
    pub fn on_audio_played(&self, callback: AudioPlayedCallback) -> Box<dyn FnOnce() + Send> {
        self.observers.played.add(callback)
    }
    /// Cumulative mono response samples rendered for this session, excluding device silence.
    #[doc(hidden)]
    pub fn rendered_samples(&self, session: &VoiceSession) -> u64 {
        self.media().map_or(0, |media| {
            media.with_speaker(session, |s| s.rendered_samples)
        })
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
    fn supports_playback_callback(&self) -> bool {
        true
    }
    fn on_audio_played(&self, callback: AudioPlayedCallback) -> Option<Box<dyn FnOnce() + Send>> {
        Some(self.observers.physical.add(callback))
    }
    fn on_aec_tap(&self, callback: echo_taps::Callback) -> Option<Box<dyn FnOnce() + Send>> {
        self.options.aec.as_ref()?;
        Some(self.observers.aec_taps.add(callback))
    }
    fn feeds_aec_reference(&self) -> bool {
        self.options.aec.is_some()
    }
    fn rendered_audio(&self, session: &VoiceSession) -> Option<std::time::Duration> {
        let media = self.media()?;
        let samples = media.with_speaker(session, |s| s.rendered_samples);
        let rate = u64::from(media.output_rate);
        Some(std::time::Duration::new(
            samples / rate,
            u32::try_from((samples % rate) * 1_000_000_000 / rate).ok()?,
        ))
    }
    fn capabilities(&self) -> VoiceCapability {
        if self.options.aec.is_some() {
            VoiceCapability::INTERRUPTION | VoiceCapability::NATIVE_AEC
        } else {
            VoiceCapability::INTERRUPTION
        }
    }
    fn accept<'a>(&'a self, _: &'a VoiceSession, _: VoiceConnection) -> VoiceFuture<'a> {
        Box::pin(async {
            Err("microphone capture requires a shared session; use accept_shared".into())
        })
    }
    fn accept_shared(&self, session: Arc<VoiceSession>, _: VoiceConnection) -> VoiceFuture<'_> {
        Box::pin(async move {
            // Dropped or failed before the session opened, it holds nothing.
            let hold = self.hold_focus(&session).await;
            let opened = async {
                if let Some(replay) = self.prepare(&session).await? {
                    replay.finish(self).await?;
                }
                Ok::<_, ChannelError>(())
            }
            .await;
            // A failed opening releases what it took, never a hold the same
            // session took when it opened before.
            match hold {
                Some(hold) if opened.is_err() => hold.release().await,
                Some(hold) => hold.keep(),
                None => {}
            }
            opened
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
            match audio {
                VoiceAudio::Bytes(data) => {
                    if let Some(media) = self.media() {
                        let dropped = media.append(session, &data)?;
                        if dropped > 0 {
                            tracing::warn!(dropped, "local speaker dropped excess PCM bytes");
                        }
                    }
                }
                VoiceAudio::Stream(chunks) => {
                    let media = self.media().ok_or("local speaker is closed")?;
                    stream::play(&media, session, chunks).await?;
                }
            }
            Ok(())
        })
    }
    fn interrupt(&self, session: &VoiceSession) {
        tracing::debug!(target: "roomkit_providers_local_audio::latency", "Local speaker interrupt requested");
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
            {
                let _guard = self.lifecycle.lock().await;
                self.detach(session, None);
            }
            self.release_focus(&session.id).await;
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let _guard = self.lifecycle.lock().await;
            drop(lock(&self.running).take());
            let focused = std::mem::take(&mut *lock(&self.focused));
            if let Some(focus) = &self.options.audio_focus {
                for holder in focused {
                    focus.abandon(&holder).await;
                }
            }
            if let Some(aec) = &self.options.aec {
                aec.close();
            }
            Ok(())
        })
    }
}

/// A session's hold on the focus while it opens: dropped with an accept its
/// caller gave up, it abandons the focus for that session.
struct FocusHold<'a> {
    focus: Option<roomkit::voice::AudioFocus>,
    focused: &'a Mutex<Vec<String>>,
    holder: String,
}

impl FocusHold<'_> {
    /// The session opened: it holds the focus until it ends.
    fn keep(mut self) {
        self.focus = None;
    }
    /// The session did not open: it holds nothing.
    async fn release(mut self) {
        if let Some(focus) = self.focus.take() {
            lock(self.focused).retain(|h| *h != self.holder);
            focus.abandon(&self.holder).await;
        }
    }
}

impl Drop for FocusHold<'_> {
    fn drop(&mut self) {
        let Some(focus) = self.focus.take() else {
            return;
        };
        let holder = std::mem::take(&mut self.holder);
        lock(self.focused).retain(|h| *h != holder);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { focus.abandon(&holder).await });
        }
    }
}

#[cfg(test)]
mod tests;
