//! Select the source interface per peer without connecting the shared SIP listener.
use super::signaling::{Endpoint, token};
use aiosipua::{dialog::via, headers::Via};
use roomkit::ChannelError;
use std::net::{IpAddr, SocketAddr, UdpSocket};

pub(super) struct Route {
    pub signaling: SocketAddr,
    pub media_bind: IpAddr,
}

impl Route {
    pub(super) fn via(&self) -> Via {
        via(
            &self.signaling.ip().to_string(),
            self.signaling.port().into(),
            "UDP",
            &format!("z9hG4bK{}", token()),
        )
    }

    pub(super) fn contact(&self) -> String {
        format!("<sip:roomkit@{}>", self.signaling)
    }
}

pub(super) fn unicast(ip: IpAddr) -> bool {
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

impl Endpoint {
    pub(super) fn accepts(&self, peer: SocketAddr) -> bool {
        peer != self.local
            && peer.port() != 0
            && unicast(peer.ip())
            && peer.is_ipv4() == self.local.is_ipv4()
            && (!self.local.ip().is_loopback() || peer.ip().is_loopback())
            && self
                .options
                .trusted_peers
                .as_ref()
                .is_none_or(|peers| peers.contains(&peer))
    }

    pub(super) fn route(&self, peer: SocketAddr) -> Result<Route, ChannelError> {
        if !self.accepts(peer) {
            return Err("SIP peer is not permitted".into());
        }
        let mut local = self.local;
        if local.ip().is_unspecified() {
            // UDP connect selects a source address without sending a datagram.
            let probe = UdpSocket::bind((local.ip(), 0))?;
            probe.connect(peer)?;
            local.set_ip(probe.local_addr()?.ip());
        }
        if !unicast(local.ip()) || peer == local {
            return Err("invalid SIP route".into());
        }
        let media_bind = if self.options.local_rtp_ip.is_unspecified() {
            local.ip()
        } else {
            self.options.local_rtp_ip
        };
        let advertised = self.options.advertised_ip.unwrap_or(local.ip());
        Ok(Route {
            signaling: SocketAddr::new(advertised, local.port()),
            media_bind,
        })
    }
}
