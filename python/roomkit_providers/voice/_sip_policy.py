"""Optional SIP endpoint and SDP destination restrictions for UDP backends."""

from __future__ import annotations

from ipaddress import IPv6Address, ip_address
from typing import Any

Address = tuple[str, int]


class SipPolicy:
    """Snapshot a deployment's SIP endpoints and additional media relays."""

    def __init__(
        self,
        local: Address,
        peers: list[Address] | None,
        relays: list[str] | None,
        symmetric_rtp: bool,
    ) -> None:
        if symmetric_rtp:
            raise ValueError("symmetric_rtp can change a restricted RTP destination")
        self._local = ip_address(local[0] or "0.0.0.0")
        self.peers = None if peers is None else frozenset(self._peer(p) for p in peers)
        if self.peers and (str(self._local), local[1]) in self.peers:
            raise ValueError("SIP peer cannot be the listener itself")
        self._relays = frozenset(self._ip(host) for host in relays or ())

    def _ip(self, host: str) -> str:
        if not isinstance(host, str):
            raise ValueError("expected an IP literal")
        ip = ip_address(host)
        if (
            ip.version != self._local.version
            or ip.is_unspecified
            or ip.is_multicast
            or host == "255.255.255.255"
            or isinstance(ip, IPv6Address)
            and (ip.ipv4_mapped or ip.is_link_local or ip.scope_id)
        ):
            raise ValueError("expected a unicast IP matching the SIP listener")
        return str(ip)

    def _peer(self, addr: Address) -> Address:
        host, port = addr
        if type(port) is not int or not 0 < port <= 65535:
            raise ValueError("invalid SIP peer port")
        host = self._ip(host)
        if self._local.is_loopback and not ip_address(host).is_loopback:
            raise ValueError("non-local SIP peer on a loopback listener")
        return (host, port)

    def permits(self, addr: Address) -> bool:
        if self.peers is None:
            return True
        try:
            return self._peer(addr) in self.peers
        except ValueError:
            return False

    def require_peer(self, addr: Address) -> None:
        if not self.permits(addr):
            raise ValueError("SIP peer is not permitted")

    def allows_media(self, sdp: Any, peer: Address, *, refresh: bool = False) -> bool:
        if sdp is None:
            return True
        for address in (sdp.rtp_address, sdp.video_rtp_address):
            if address is None:
                continue
            host, port = address
            # A hold during a refresh keeps the previous destination.
            if refresh and (port == 0 or host in ("0.0.0.0", "::")):
                continue
            if not 0 < port < 65535:
                return False
            try:
                ip = self._ip(host)
                if ip not in self._relays and ip != self._ip(peer[0]):
                    return False
            except ValueError:
                return False
        return True


def restricted_udp(transport_cls: Any, local_addr: Address, policy: SipPolicy) -> Any:
    """Filter requests and responses before delivery to either SIP agent."""

    class RestrictedUDP(transport_cls):
        async def start(self) -> None:
            # SipUAS installs the handler just before starting the listener.
            receive = self.on_message

            def dispatch(message: Any, addr: Address) -> None:
                if policy.permits(addr):
                    receive(message, addr)

            self.on_message = dispatch
            await super().start()

        def send(self, message: Any, addr: Address) -> None:
            policy.require_peer(addr)
            super().send(message, addr)

    return RestrictedUDP(local_addr=local_addr)
