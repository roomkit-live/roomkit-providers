//! Receive and transmit policy shared by the two media paths of a SIP call.

#[cfg(feature = "sip")]
use roomkit::ChannelError;

/// RTP audio options. Packet counts refer to the jitter buffer, not the
/// application playback queue. The RTP clock for G.722 stays at 8 kHz.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each independent RTP feature can be enabled on its own"
)]
pub struct SipAudioOptions {
    /// Power-of-two jitter window, at most 65536 packets.
    pub jitter_capacity: usize,
    /// Complete packets to buffer before delivery.
    pub jitter_prefetch: usize,
    /// Advance past missing packets instead of waiting for the window to fill.
    pub skip_audio_gaps: bool,
    /// Conceal lost audio using the most recent frame.
    pub plc: bool,
    /// Send comfort noise during gaps after outgoing speech.
    pub cn: bool,
    /// Comfort noise payload type.
    pub cn_payload_type: u8,
    /// Deliver audio on a 20 ms clock instead of on packet arrival.
    pub playout: bool,
    /// Upper bound on the adaptive playout delay.
    pub playout_max_delay_ms: u32,
    /// Repeat the preceding datagram after each new datagram.
    pub duplicate_tx: bool,
}

impl Default for SipAudioOptions {
    fn default() -> Self {
        Self {
            jitter_capacity: 32,
            jitter_prefetch: 0,
            skip_audio_gaps: true,
            plc: true,
            cn: false,
            cn_payload_type: 13,
            playout: false,
            playout_max_delay_ms: 200,
            duplicate_tx: false,
        }
    }
}

impl SipAudioOptions {
    pub(super) fn direct() -> Self {
        Self {
            jitter_capacity: 16,
            jitter_prefetch: 4,
            skip_audio_gaps: false,
            ..Self::default()
        }
    }

    #[cfg(feature = "sip")]
    pub(crate) fn validate(self, dtmf: u8) -> Result<(), ChannelError> {
        if !self.jitter_capacity.is_power_of_two()
            || self.jitter_capacity > 65536
            || self.jitter_prefetch >= self.jitter_capacity
        {
            return Err("invalid SIP jitter configuration".into());
        }
        if matches!(self.cn_payload_type, 0 | 8 | 9 | 128..) || self.cn_payload_type == dtmf {
            return Err("invalid SIP comfort noise payload type".into());
        }
        if self.playout && !(20..=60_000).contains(&self.playout_max_delay_ms) {
            return Err("invalid SIP playout delay".into());
        }
        Ok(())
    }
}
