"""Conference settings. Resolve environment defaults when connecting."""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from datetime import timedelta


@dataclass
class LiveKitConfig:
    """Connection and behaviour settings for :class:`LiveKitConferenceBackend`.

    ``url``, ``api_key`` and ``api_secret`` fall back to LiveKit's own
    environment variables — ``LIVEKIT_URL``, ``LIVEKIT_API_KEY``,
    ``LIVEKIT_API_SECRET`` — so a deployment that already sets them needs no
    RoomKit-specific configuration. The URL is the signalling one (``ws://`` or
    ``wss://``); it is what clients are handed, and the server API derives its
    own endpoint from it.
    """

    url: str | None = None
    """Signalling endpoint. Defaults to ``LIVEKIT_URL``."""

    api_key: str | None = field(default=None, repr=False)
    """API key. Defaults to ``LIVEKIT_API_KEY``."""

    api_secret: str | None = field(default=None, repr=False)
    """API secret. Defaults to ``LIVEKIT_API_SECRET``. Kept out of ``repr()``."""

    access_ttl: timedelta = timedelta(minutes=15)
    """How long a minted credential stays valid.

    Short by default: the credential leaves the process, and RFC section 12.10.2
    recommends short-lived ones. Long enough that a client which fetches its
    token then asks the user for microphone permission still gets in.
    """

    audio_sample_rate: int = 48_000
    """Rate to ask LiveKit's decoder for on subscribed audio tracks.

    48 kHz is Opus's own rate and LiveKit's default, so it is the closest thing
    to "what the publisher sent". Normalising it to what a recognizer wants is
    the lane's job (RFC section 12.10.4), not this backend's — every frame
    declares the format it arrives in.
    """

    audio_channels: int = 1
    """Channel count to ask for on subscribed audio tracks.

    Mono because that is what the pipeline works in and what LiveKit defaults
    to. Set it to 2 to have the SFU hand over a stereo publisher's audio
    unmixed, and the lane's downmix do the work instead.
    """

    publish_queue_ms: int = 300
    """How much of the AI's voice LiveKit may buffer ahead of playout.

    The buffer is what keeps the bot's speech gap-free when synthesis
    stutters. It is not what a participant who interrupts must sit through: a
    barge-in discards it (``stop_playback``, RFC section 12.10.3), and the
    size bounds only what keeps playing when that gesture fails or a chunk
    already on its way lands behind it. 300 ms keeps even that residue within
    the range a person reads as responsive.
    """

    remote_unmute: bool = False
    """Whether the server allows unmuting someone else's track.

    Off by default because LiveKit's own default is off: unmuting a remote
    microphone needs ``room.enable_remote_unmute`` in the server configuration.
    Setting this without that is how a moderation UI comes to offer a button the
    server refuses, so the capability is declared only when an integrator says
    the server was configured for it.
    """

    sip_gateway: bool = False
    """Whether PSTN participants can dial into this deployment's conferences.

    Off by default for the same reason: LiveKit's SIP service needs a trunk and
    a dispatch rule before a phone can reach a room. When it is on, dial-ins
    arrive as ordinary participants whose ``sip.`` attributes this backend
    asserts, and identity resolution can reach them.
    """

    room_metadata_key: str = "roomkit"
    """Key under which ``ensure_room`` metadata is stored in LiveKit's room.

    LiveKit's room metadata is one opaque string. Nesting under a key rather
    than writing the mapping at the top level leaves room for whatever else a
    deployment keeps there.
    """


def connection_settings(config: LiveKitConfig) -> tuple[str, str, str]:
    """Explicit values take precedence over the server's environment settings."""
    url = config.url or os.getenv("LIVEKIT_URL")
    api_key = config.api_key or os.getenv("LIVEKIT_API_KEY")
    api_secret = config.api_secret or os.getenv("LIVEKIT_API_SECRET")
    if not url:
        raise ValueError(
            "LiveKitConferenceBackend needs a signalling URL: pass "
            "LiveKitConfig(url=...) or set LIVEKIT_URL"
        )
    if not api_key or not api_secret:
        raise ValueError(
            "LiveKitConferenceBackend needs an API key and secret: pass them on "
            "LiveKitConfig or set LIVEKIT_API_KEY and LIVEKIT_API_SECRET"
        )
    return url, api_key, api_secret
