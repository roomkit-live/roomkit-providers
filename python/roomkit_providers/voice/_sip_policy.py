"""Optional SIP endpoint and SDP destination restrictions for UDP backends."""

from __future__ import annotations

from ipaddress import IPv6Address, ip_address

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
