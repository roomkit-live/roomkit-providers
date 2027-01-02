"""Loopback port reservations for native audio and video transports."""

import socket
from contextlib import ExitStack

LOCAL = "127.0.0.1"


def udp_ports(*sizes: int) -> list[int]:
    """Find disjoint loopback ranges for SIP and adjacent RTP/RTCP sockets."""

    def reserve(sockets: ExitStack, size: int) -> int:
        for _ in range(64):
            with ExitStack() as attempt:
                sock = attempt.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
                sock.bind((LOCAL, 0))
                port = sock.getsockname()[1]
                if port % 2 or port + size > 65536:
                    continue
                try:
                    for offset in range(1, size):
                        extra = attempt.enter_context(
                            socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                        )
                        extra.bind((LOCAL, port + offset))
                except OSError:
                    continue
                sockets.enter_context(attempt.pop_all())
                return port
        raise RuntimeError("No free loopback port range")

    with ExitStack() as sockets:
        return [reserve(sockets, size) for size in sizes]
