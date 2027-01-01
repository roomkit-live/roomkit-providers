use crate::PortAllocator;
use roomkit::{ChannelError, model::RoomId};
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

/// Configuration shared by all calls on one SIP socket.
#[derive(Clone)]
pub struct SipVoiceBackendOptions {
    /// Local signaling address. Port zero selects an ephemeral port.
    pub local_sip_addr: SocketAddr,
    /// Local RTP interface. Use the same loopback IP as signaling.
    pub local_rtp_ip: IpAddr,
    /// Optional public IP for Via, Contact and SDP. Socket bindings and ports stay local.
    pub advertised_ip: Option<IpAddr>,
    /// Static credentials for inbound calls. An empty table disables static authentication.
    pub auth_users: BTreeMap<String, String>,
    /// Realm advertised in inbound challenges.
    pub auth_realm: String,
    /// First local RTP port.
    pub rtp_port_start: u16,
    /// Exclusive end of the RTP port range.
    pub rtp_port_end: u16,
    /// Permitted G.711 payloads, PCMU (0) and PCMA (8).
    pub supported_codecs: Vec<u8>,
    /// Dynamic telephone-event payload in outgoing offers.
    pub dtmf_payload_type: u8,
    /// Concurrent calls including unconfirmed invitations. Zero means unlimited.
    pub max_sessions: usize,
    /// Maximum wait for the first RTP packet. Zero disables the check.
    pub rtp_establishment_timeout: Duration,
    /// Maximum gap between inbound RTP packets. Zero disables the check.
    pub rtp_inactivity_timeout: Duration,
}
impl Default for SipVoiceBackendOptions {
    fn default() -> Self {
        Self {
            local_sip_addr: (Ipv4Addr::LOCALHOST, 5060).into(),
            local_rtp_ip: Ipv4Addr::LOCALHOST.into(),
            advertised_ip: None,
            auth_users: BTreeMap::new(),
            auth_realm: "roomkit".into(),
            rtp_port_start: 10000,
            rtp_port_end: 20000,
            supported_codecs: vec![0, 8],
            dtmf_payload_type: 101,
            max_sessions: 0,
            rtp_establishment_timeout: Duration::from_secs(60),
            rtp_inactivity_timeout: Duration::from_secs(30),
        }
    }
}
impl SipVoiceBackendOptions {
    pub(super) fn validate(&self) -> Result<(), ChannelError> {
        if !super::auth::valid_field(&self.auth_realm) {
            return Err("invalid SIP authentication realm".into());
        }
        if !self.local_sip_addr.ip().is_loopback()
            || !self.local_rtp_ip.is_loopback()
            || self.local_sip_addr.ip() != self.local_rtp_ip
        {
            return Err("direct SIP requires a single loopback address".into());
        }
        if self
            .advertised_ip
            .is_some_and(|ip| !unicast(ip) || ip.is_ipv4() != self.local_sip_addr.is_ipv4())
        {
            return Err("invalid advertised SIP address".into());
        }
        if self.supported_codecs.is_empty()
            || !self.supported_codecs.iter().all(|pt| matches!(pt, 0 | 8))
            || !(96..=127).contains(&self.dtmf_payload_type)
        {
            return Err("invalid SIP codec or telephone-event payload".into());
        }
        if self.rtp_port_start == 0 || self.rtp_port_start >= self.rtp_port_end {
            return Err("invalid SIP media port range".into());
        }
        Ok(())
    }
    pub(super) fn allocator(&self) -> PortAllocator {
        PortAllocator {
            port_range: (self.rtp_port_start, self.rtp_port_end),
        }
    }
}

/// Options for one outbound invitation.
#[derive(Clone, Debug)]
pub struct DialOptions {
    /// Room for this leg. Defaults to the generated call ID.
    pub room_id: Option<RoomId>,
    /// Voice channel for this leg.
    pub channel_id: String,
    /// G.711 payload type.
    pub codec: u8,
    /// How long to wait for a final answer.
    pub timeout: Duration,
    /// Credentials for a 401 or 407 challenge from this peer.
    pub auth: Option<super::SipDigestAuth>,
    /// Application-specific X- headers, including X-Room-ID or X-Session-ID.
    pub extra_headers: Vec<(String, String)>,
}
impl Default for DialOptions {
    fn default() -> Self {
        Self {
            room_id: None,
            channel_id: "voice".into(),
            codec: 0,
            timeout: Duration::from_secs(30),
            auth: None,
            extra_headers: vec![],
        }
    }
}

impl std::fmt::Debug for SipVoiceBackendOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SipVoiceBackendOptions")
            .field("supported_codecs", &self.supported_codecs)
            .field("max_sessions", &self.max_sessions)
            .field("authentication", &!self.auth_users.is_empty())
            .finish_non_exhaustive()
    }
}

fn unicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(addr) => !(addr.is_unspecified() || addr.is_broadcast() || addr.is_multicast()),
        IpAddr::V6(addr) => {
            !(addr.is_unspecified()
                || addr.is_multicast()
                || addr.to_ipv4_mapped().is_some()
                || addr.is_unicast_link_local())
        }
    }
}
