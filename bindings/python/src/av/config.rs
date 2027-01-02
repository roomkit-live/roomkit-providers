use super::{Backend, SipVoiceBackend, invalid};
use pyo3::{exceptions::PyValueError, prelude::*};
use roomkit_providers_rtp::{
    PortAllocator, RtpVideoBackend, RtpVideoBackendOptions, RtpVoiceBackend,
    RtpVoiceBackendOptions,
    sip::{SipAudioOptions, SipVideoBackend, SipVideoBackendOptions, SipVoiceBackendOptions},
};
use serde::Deserialize;
use std::{collections::BTreeMap, net::IpAddr, sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Direct {
    local_addr: (String, u16),
    remote_addr: Option<(String, u16)>,
    payload_type: u8,
    clock_rate: u32,
    dtmf_payload_type: u8,
    rtcp_interval: f64,
    port_allocator: Option<(u16, u16)>,
    #[serde(default)]
    video_local_addr: (String, u16),
    #[serde(default)]
    video_remote_addr: Option<(String, u16)>,
    #[serde(default)]
    video_payload_type: u8,
    #[serde(default)]
    video_clock_rate: u32,
    #[serde(default)]
    video_port_allocator: Option<(u16, u16)>,
}
impl Direct {
    fn options(self) -> RtpVideoBackendOptions {
        RtpVideoBackendOptions {
            voice: RtpVoiceBackendOptions {
                local_addr: self.local_addr,
                remote_addr: self.remote_addr,
                payload_type: self.payload_type,
                clock_rate: self.clock_rate,
                dtmf_payload_type: self.dtmf_payload_type,
                rtcp_interval: self.rtcp_interval,
                port_allocator: self
                    .port_allocator
                    .map(|port_range| PortAllocator { port_range }),
            },
            video_local_addr: self.video_local_addr,
            video_remote_addr: self.video_remote_addr,
            video_payload_type: self.video_payload_type,
            video_clock_rate: self.video_clock_rate,
            video_port_allocator: self
                .video_port_allocator
                .map(|port_range| PortAllocator { port_range }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "These switches mirror the independent SIP audio options"
)]
struct Sip {
    user_agent: Option<String>,
    server_name: String,
    jitter_capacity: usize,
    jitter_prefetch: usize,
    skip_audio_gaps: bool,
    plc: bool,
    cn: bool,
    cn_payload_type: u8,
    playout: bool,
    playout_max_delay_ms: u32,
    duplicate_tx: bool,
    local_sip_addr: (IpAddr, u16),
    local_rtp_ip: IpAddr,
    advertised_ip: Option<IpAddr>,
    trusted_peers: Option<Vec<(IpAddr, u16)>>,
    trusted_media_ips: Option<Vec<IpAddr>>,
    auth_users: BTreeMap<String, String>,
    auth_realm: String,
    rtp_port_start: u16,
    rtp_port_end: u16,
    supported_codecs: Vec<u8>,
    dtmf_payload_type: u8,
    max_sessions: usize,
    rtp_establishment_timeout: f64,
    rtp_inactivity_timeout: f64,
    supported_video_codecs: Vec<String>,
}
impl Sip {
    fn options(self) -> PyResult<SipVideoBackendOptions> {
        let voice = SipVoiceBackendOptions {
            user_agent: self.user_agent,
            server_name: self.server_name,
            audio: SipAudioOptions {
                jitter_capacity: self.jitter_capacity,
                jitter_prefetch: self.jitter_prefetch,
                skip_audio_gaps: self.skip_audio_gaps,
                plc: self.plc,
                cn: self.cn,
                cn_payload_type: self.cn_payload_type,
                playout: self.playout,
                playout_max_delay_ms: self.playout_max_delay_ms,
                duplicate_tx: self.duplicate_tx,
            },
            local_sip_addr: self.local_sip_addr.into(),
            local_rtp_ip: self.local_rtp_ip,
            advertised_ip: self.advertised_ip,
            trusted_peers: self
                .trusted_peers
                .map(|list| list.into_iter().map(Into::into).collect()),
            trusted_media_ips: self.trusted_media_ips,
            auth_users: self.auth_users,
            auth_realm: self.auth_realm,
            rtp_port_start: self.rtp_port_start,
            rtp_port_end: self.rtp_port_end,
            supported_codecs: self.supported_codecs,
            dtmf_payload_type: self.dtmf_payload_type,
            max_sessions: self.max_sessions,
            rtp_establishment_timeout: Duration::try_from_secs_f64(self.rtp_establishment_timeout)
                .map_err(invalid)?,
            rtp_inactivity_timeout: Duration::try_from_secs_f64(self.rtp_inactivity_timeout)
                .map_err(invalid)?,
        };
        Ok(SipVideoBackendOptions {
            voice,
            supported_video_codecs: self.supported_video_codecs,
        })
    }
}

pub(super) enum Control {
    Rtp(Arc<RtpVoiceBackend>),
    Realtime,
    Sip(Arc<SipVoiceBackend>),
}
pub(super) fn make(kind: &str, raw: &str) -> PyResult<(Arc<Backend>, Control)> {
    let bad = |_: serde_json::Error| PyValueError::new_err("invalid call transport options");
    match kind {
        "rtp" | "rtp_voice" => {
            let options = serde_json::from_str::<Direct>(raw).map_err(bad)?.options();
            if kind == "rtp_voice" {
                let phone = Arc::new(RtpVoiceBackend::new(options.voice));
                return Ok((
                    Backend::audio(Arc::<RtpVoiceBackend>::clone(&phone)),
                    Control::Rtp(phone),
                ));
            }
            let combined = RtpVideoBackend::new(options);
            let phone = Arc::clone(&combined);
            Ok((Backend::combined(Arc::new(combined)), Control::Rtp(phone)))
        }
        "sip" | "sip_voice" => {
            let options = serde_json::from_str::<Sip>(raw).map_err(bad)?.options()?;
            if kind == "sip_voice" {
                let phone = Arc::new(SipVoiceBackend::new(options.voice));
                return Ok((
                    Backend::audio(Arc::<SipVoiceBackend>::clone(&phone)),
                    Control::Sip(phone),
                ));
            }
            let sip = SipVideoBackend::new(options);
            let voice = Arc::clone(&sip);
            Ok((Backend::combined(Arc::new(sip)), Control::Sip(voice)))
        }
        _ => Err(PyValueError::new_err("unknown call transport")),
    }
}
