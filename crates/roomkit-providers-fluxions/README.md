# Fluxions speech synthesis

Construct `FluxionsTTSProvider::new(FluxionsTTSConfig::new(key))` to use
the hosted Vui service. The provider sends text to Fluxions and streams
24 kHz mono PCM16. The account key grants access to cloned voices.

Use `list_voices` to inspect the hosted and account voices. A short voice
name resolves to the current checkpoint. On a 404 the provider refreshes
the catalogue and tries the replacement once. Each render is independent.

Python exposes the same configuration and provider names in
`roomkit_providers.tts.fluxions`. Pass the credential as `api_key=`.
