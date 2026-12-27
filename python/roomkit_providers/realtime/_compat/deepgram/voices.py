"""The offline voice catalog is shared with the native provider."""

from roomkit_providers.realtime.deepgram import DeepgramAgentProvider

VOICES = DeepgramAgentProvider.available_voices()
