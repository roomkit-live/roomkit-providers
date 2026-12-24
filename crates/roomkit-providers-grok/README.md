# Grok speech synthesis

Use `GrokTTSProvider::new(GrokTTSConfig::new(key))` for the default voice.
Complete requests use HTTP. Live text opens one WebSocket per reply.
Selecting WAV yields WAV for a complete file and headerless PCM for a stream.
MP3, A-law and mu-law preserve their codec on both transports.

Python exposes `GrokTTSConfig`, `GrokTTSProvider` and `GROK_VOICES` in
`roomkit_providers.tts.grok`. Pass `api_key=` by name.
