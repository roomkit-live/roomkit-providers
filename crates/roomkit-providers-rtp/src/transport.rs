use super::media::{Format, Receiver, Transport};
use roomkit::{ChannelError, model::Metadata};
use serde_json::json;
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};
use tokio::net::lookup_host;

/// Reserve an even RTP port and its adjacent RTCP port by binding both
/// for the lifetime of the session.
#[derive(Clone, Copy, Debug)]
pub struct PortAllocator {
    /// Start and exclusive end of the range of RTP ports.
    pub port_range: (u16, u16),
}

impl Default for PortAllocator {
    fn default() -> Self {
        Self {
            port_range: (10000, 20000),
        }
    }
}

impl PortAllocator {
    pub(super) fn bind(self, ip: IpAddr) -> io::Result<Sockets> {
        let (start, end) = self.port_range;
        let first = start.max(2);
        for port in (first.saturating_add(first % 2)..end).step_by(2) {
            match Sockets::bind(SocketAddr::new(ip, port)) {
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => (),
                result => return result,
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "no available RTP/RTCP port pair",
        ))
    }
}

/// Settings for a mono RTP audio session.
#[derive(Clone, Debug)]
pub struct RtpVoiceBackendOptions {
    /// Local host and port. Port zero lets the OS choose.
    pub local_addr: (String, u16),
    /// Default remote host and RTP port, overridable on connect.
    pub remote_addr: Option<(String, u16)>,
    /// Payload type for PCMU (0), PCMA (8), G.722 (9) or L16 (11).
    pub payload_type: u8,
    /// Media ticks per second, 8000 for G.711 and G.722.
    pub clock_rate: u32,
    /// Telephone-event payload type, normally 101.
    pub dtmf_payload_type: u8,
    /// Mean interval between RTCP reports in seconds.
    pub rtcp_interval: f64,
    /// Optional range for the local RTP and RTCP sockets.
    pub port_allocator: Option<PortAllocator>,
}

impl Default for RtpVoiceBackendOptions {
    fn default() -> Self {
        Self {
            local_addr: ("0.0.0.0".into(), 0),
            remote_addr: None,
            payload_type: 0,
            clock_rate: 8000,
            dtmf_payload_type: 101,
            rtcp_interval: 5.0,
            port_allocator: None,
        }
    }
}

pub(super) struct Sockets {
    pub media: UdpSocket,
    pub control: UdpSocket,
}

impl Sockets {
    pub(super) async fn open(
        addr: &(String, u16),
        remote: &(String, u16),
        allocator: Option<PortAllocator>,
        leased: Option<u16>,
    ) -> Result<Self, ChannelError> {
        let local = lookup_host((addr.0.as_str(), addr.1))
            .await?
            .next()
            .ok_or("cannot resolve local RTP address")?;
        let peer = lookup_host((remote.0.as_str(), remote.1))
            .await?
            .find(|addr| addr.is_ipv4() == local.is_ipv4())
            .ok_or("cannot resolve remote RTP address")?;
        let sockets = if let Some(port) = leased {
            if allocator.is_some() || port == 0 || port % 2 != 0 {
                return Err("expected an exclusive even RTP port lease".into());
            }
            Sockets::bind(SocketAddr::new(local.ip(), port))?
        } else if let Some(ports) = allocator {
            ports.bind(local.ip())?
        } else {
            Sockets::bind(local)?
        };
        sockets.connect(peer)?;
        Ok(sockets)
    }

    fn bind(local: SocketAddr) -> io::Result<Self> {
        // A peer derives RTCP from the actual media port even if the
        // caller let the OS select it. Keep both sockets bound throughout.
        for _ in 0..64 {
            let media = UdpSocket::bind(local)?;
            let mut addr = media.local_addr()?;
            let Some(next) = addr.port().checked_add(1) else {
                if local.port() == 0 {
                    continue;
                }
                return Err(io::ErrorKind::InvalidInput.into());
            };
            addr.set_port(next);
            let control = match UdpSocket::bind(addr) {
                Err(e) if local.port() == 0 && e.kind() == io::ErrorKind::AddrInUse => continue,
                result => result?,
            };
            media.set_nonblocking(true)?;
            control.set_nonblocking(true)?;
            return Ok(Self { media, control });
        }
        Err(io::ErrorKind::AddrInUse.into())
    }

    #[cfg(feature = "sip")]
    pub(super) fn retarget(&self, peer: SocketAddr) -> io::Result<SocketAddr> {
        let previous = self.media.peer_addr()?;
        if peer != previous
            && let Err(error) = self.connect(peer)
        {
            self.connect(previous)?;
            return Err(error);
        }
        Ok(previous)
    }

    pub(super) fn connect(&self, remote: SocketAddr) -> io::Result<()> {
        self.media.connect(remote)?;
        let mut control = remote;
        control.set_port(
            remote
                .port()
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidInput)?,
        );
        self.control.connect(control)
    }
}

impl RtpVoiceBackendOptions {
    pub(super) async fn open(
        &self,
        metadata: &mut Metadata,
        port: Option<u16>,
    ) -> Result<(Arc<Transport>, Receiver), ChannelError> {
        let format = Format::new(self)?;
        let interval = Duration::try_from_secs_f64(self.rtcp_interval)?;
        if interval.is_zero() || interval.as_secs() > u64::from(u32::MAX) {
            return Err("invalid RTCP interval".into());
        }
        let remote: (String, u16) = match metadata.remove("remote_addr") {
            Some(value) if !value.is_null() => {
                serde_json::from_value(value).map_err(|_| "remote_addr must be [host, port]")?
            }
            _ => self.remote_addr.clone().ok_or("missing RTP remote_addr")?,
        };
        if matches!(remote.1, 0 | u16::MAX) {
            return Err("invalid remote RTP port".into());
        }
        let sockets = Sockets::open(&self.local_addr, &remote, self.port_allocator, port).await?;
        metadata.insert("remote_addr".into(), json!(remote));
        metadata.insert("payload_type".into(), json!(self.payload_type));
        metadata.insert("clock_rate".into(), json!(self.clock_rate));
        if self.payload_type == 9 {
            for key in [
                "input_sample_rate",
                "output_sample_rate",
                "codec_sample_rate",
            ] {
                metadata.insert(key.into(), json!(format.sample_rate()));
            }
        }
        metadata.insert("backend".into(), json!("rtp"));
        Transport::open(format, sockets, interval)
    }
}
