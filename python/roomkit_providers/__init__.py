"""RoomKit's providers, implemented in Rust.

A provider here is a RoomKit provider: it is given to RoomKit as RoomKit's
own is. The providers are filed by kind, then by vendor, one module each,
and each module holds the provider's class and its configuration:

    roomkit_providers.audio_telemetry   passive audio monitoring
    roomkit_providers.local_models  catalogue, downloads and offline cache
    roomkit_providers.llm        the providers of language models
    roomkit_providers.image      the image providers
    roomkit_providers.stt        the speech recognizers
    roomkit_providers.tts        the speech synthesizers
    roomkit_providers.realtime   speech-to-speech conversations
    roomkit_providers.whatsapp   linked devices, text, voice and video
"""

__version__ = "0.31.0"

__all__ = ["__version__"]
