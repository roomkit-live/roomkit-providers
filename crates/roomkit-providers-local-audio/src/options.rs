//! Device selection and microphone and speaker timing.
use roomkit::ChannelError;
pub(super) const QUEUE_SECONDS: u32 = 30;

/// Select an input or output from its direction's CPAL device list.
#[derive(Clone, Debug)]
pub enum AudioDevice {
    /// Zero-based index in the device list.
    Index(usize),
    /// Exact device name or stable CPAL device ID.
    Name(String),
}

/// Local audio settings. RoomKit sessions send and receive mono PCM16.
#[derive(Clone, Debug)]
pub struct LocalAudioOptions {
    /// Optional echo canceller shared by the microphone and its actual speaker reference.
    pub aec: Option<std::sync::Arc<dyn roomkit::voice::AecProvider>>,
    /// Microphone selection. An omitted selector uses the system default.
    pub input_device: Option<AudioDevice>,
    /// Playback device selection. An omitted selector uses the system default.
    pub output_device: Option<AudioDevice>,
    /// Preferred microphone rate in Hz.
    pub input_sample_rate: u32,
    /// Preferred speaker rate in Hz.
    pub output_sample_rate: u32,
    /// Requested device block size in milliseconds.
    pub block_duration_ms: u32,
    /// Response audio to collect before playback, in milliseconds.
    pub rt_prebuffer_ms: u32,
    /// Suppress captured frames during playback. Disable when using headphones.
    pub mute_mic_during_playback: bool,
    /// Lowers the other applications while a session is open (RFC §12.13):
    /// requested under each session's id before its capture starts, abandoned
    /// when it ends. `None`, the default, lowers nothing.
    pub audio_focus: Option<roomkit::voice::AudioFocus>,
}

impl Default for LocalAudioOptions {
    fn default() -> Self {
        Self {
            aec: None,
            input_device: None,
            output_device: None,
            input_sample_rate: 16_000,
            output_sample_rate: 24_000,
            block_duration_ms: 20,
            rt_prebuffer_ms: 120,
            mute_mic_during_playback: true,
            audio_focus: None,
        }
    }
}

impl LocalAudioOptions {
    pub(super) fn validate(&self) -> Result<(), ChannelError> {
        if !(1..=192_000).contains(&self.input_sample_rate)
            || !(1..=192_000).contains(&self.output_sample_rate)
        {
            return Err("audio sample rates must be between 1 and 192000 Hz".into());
        }
        if self.rt_prebuffer_ms > QUEUE_SECONDS * 1000 {
            return Err("rt_prebuffer_ms exceeds the 30-second speaker buffer".into());
        }
        if self.block_duration_ms == 0 {
            return Err("block_duration_ms must be positive".into());
        }
        Ok(())
    }
}
