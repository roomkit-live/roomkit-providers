"""The offline voice catalog is shared with the native provider."""

from roomkit_providers.realtime.elevenlabs import ElevenLabsRealtimeProvider

VOICES = ElevenLabsRealtimeProvider.available_voices()
