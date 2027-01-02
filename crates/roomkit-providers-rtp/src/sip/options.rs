use super::route::unicast;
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
    /// Audio transport configuration.
    pub audio: super::SipAudioOptions,
    /// Optional User-Agent header on responses.
    pub user_agent: Option<String>,
    /// Local SDP session name.
    pub server_name: String,
    /// Local signaling address. Port zero selects an ephemeral port.
    pub local_sip_addr: SocketAddr,
    /// Local RTP interface. An unspecified IP follows the route to the SIP peer.
    pub local_rtp_ip: IpAddr,
    /// Optional public IP for Via, Contact and SDP. Socket bindings and ports stay local.
    pub advertised_ip: Option<IpAddr>,
    /// Allowed SIP endpoints (IP and UDP port). None accepts all reachable peers.
    /// An empty list denies all peers. Digest authentication is independent.
    pub trusted_peers: Option<Vec<SocketAddr>>,
    /// Additional RTP relay IPs allowed in SDP besides the signaling peer.
    pub trusted_media_ips: Option<Vec<IpAddr>>,
    /// Static credentials for inbound calls. An empty table disables static authentication.
    pub auth_users: BTreeMap<String, String>,
    /// Realm advertised in inbound challenges.
    pub auth_realm: String,
    /// First local RTP port.
    pub rtp_port_start: u16,
    /// Exclusive end of the RTP port range.
    pub rtp_port_end: u16,
    /// Permitted payloads: G.722 (9), PCMU (0) and PCMA (8).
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
            audio: super::SipAudioOptions::default(),
            user_agent: None,
            server_name: "-".into(),
            local_sip_addr: (Ipv4Addr::LOCALHOST, 5060).into(),
            local_rtp_ip: Ipv4Addr::UNSPECIFIED.into(),
            advertised_ip: None,
            trusted_peers: None,
            trusted_media_ips: None,
            auth_users: BTreeMap::new(),
            auth_realm: "roomkit".into(),
            rtp_port_start: 10000,
            rtp_port_end: 20000,
            supported_codecs: vec![9, 0, 8],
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
        self.audio.validate(self.dtmf_payload_type)?;
        if self.server_name.is_empty()
            || self.server_name.chars().any(char::is_control)
            || self
                .user_agent
                .as_ref()
                .is_some_and(|s| s.chars().any(char::is_control))
        {
            return Err("invalid SIP user agent or SDP session name".into());
        }
        self.validate_addresses()?;
        if self.supported_codecs.is_empty()
            || !self
                .supported_codecs
                .iter()
                .all(|pt| matches!(pt, 0 | 8 | 9))
            || !(96..=127).contains(&self.dtmf_payload_type)
        {
            return Err("invalid SIP codec or telephone-event payload".into());
        }
        if self.rtp_port_start == 0 || self.rtp_port_start >= self.rtp_port_end {
            return Err("invalid SIP media port range".into());
        }
        Ok(())
    }
    fn validate_addresses(&self) -> Result<(), ChannelError> {
        let local = self.local_sip_addr.ip();
        let valid = |ip: IpAddr| unicast(ip) && ip.is_ipv4() == local.is_ipv4();
        if !local.is_unspecified() && !unicast(local) {
            return Err("invalid SIP bind address".into());
        }
        if !self.local_rtp_ip.is_unspecified() && !valid(self.local_rtp_ip) {
            return Err("invalid RTP bind address".into());
        }
        if self.advertised_ip.is_some_and(|ip| !valid(ip)) {
            return Err("invalid advertised SIP address".into());
        }
        if self.trusted_peers.iter().flatten().any(|addr| {
            !valid(addr.ip())
                || addr.port() == 0
                || *addr == self.local_sip_addr
                || (local.is_loopback() && !addr.ip().is_loopback())
        }) {
            return Err("invalid trusted SIP peer".into());
        }
        if self
            .trusted_media_ips
            .iter()
            .flatten()
            .any(|ip| !valid(*ip))
        {
            return Err("invalid trusted RTP relay".into());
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
    /// Audio payload type. Defaults to PCMU (0).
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
