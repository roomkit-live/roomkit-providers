# Changelog

User-visible changes in the Python package and Rust workspace.

## 0.34.0 — 2027-01-02

### SIP and RTP calls

- Python `SIPVoiceBackend`, `RTPVoiceBackend`, `SIPVideoBackend` and
  `RTPVideoBackend` use the Rust transport through their existing constructors.
  `SIPRealtimeTransport` uses native playback for calls on these SIP backends.
  Call and video observers each receive one end notification on local hangup.
- **Migration** — keep the existing imports. The wheel includes the media
  codecs, including G.722. Install the `sip` extra for Python invite filters
  or Python Digest credentials. The `rtp` extra remains available.
  Both SIP backends reject `symmetric_rtp=True`. Media
  addresses must match the signaling peer or an explicit `trusted_media_ips`
  entry. Register known relays before switching. Python invite filters receive
  a detached request for routing with credentials removed. Protocol traces
  report call summaries without raw packets.
- Rust SIP adds asynchronous authentication and invitation checks, configurable
  playout, jitter, redundancy and comfort noise, and optional BYE reasons.
- Rust `SipVideoBackend` accepts incoming audio and video calls, negotiates
  H.264 by default, and can also negotiate VP8 and VP9. A shared SIP
  dialog controls both tracks.
- Rust `RtpVideoBackend` adds H.264 to standalone audio calls. Ephemeral
  RTP sockets now reserve the adjacent port for RTCP feedback.
- Rust `SipRealtimeTransport` connects established calls to a realtime voice
  channel, reports the negotiated PCM rate and tracks interrupted playback.
- Rust applications can use `RtpVoiceBackend` for standalone RTP audio with
  PCMU, PCMA, G.722 or L16, keypad events, RTCP reports and playback interruption.
- The optional Rust `sip` feature adds `SipVoiceBackend` for direct calls
  and network PBX calls. The listener defaults to loopback. It supports
  Digest authentication, automatic registration renewal and best-effort
  unregistration on close.
- Rust SIP calls accept in-dialog media updates without replacing the voice
  session. `SipVoiceBackend::blind_transfer` reports the final NOTIFY status
  for an outgoing call or `None` if the outcome is unknown.
- G.722 (payload 9) uses 16 kHz mono PCM and an 8 kHz RTP clock in Rust.
  Outgoing SIP calls still default to PCMU.
- Python's standalone RTP backend now delivers G.722 as 16 kHz PCM and
  timestamps a full 20 ms packet at 160 ticks. Use payload 9 and keep the
  RTP clock at 8000 Hz.
- Rust and Python SIP applications can restrict signaling by IP and UDP port
  with `trusted_peers` and allow separate SDP relays with `trusted_media_ips`.
  Both default to the peer IP for media when both lists are omitted.
- Rust supports `SipVoiceBackendOptions.advertised_ip` for Via, Contact
  and SDP. The setting leaves local bindings and peer checks unchanged.
  Use `..Default::default()` or include the new fields in options literals.
- Python now applies `advertised_ip` to SIP Via and Contact even when
  the phone binds to a specific interface. The local socket stays bound
  to the configured address.
- Python waits up to one second for the registrar to remove a SIP contact
  during shutdown. This lets it answer a Digest challenge before closing
  the signaling socket.
- SIP audio and video calls now share admission and audio settings. Calls
  without enough RTP ports receive 503. A failed or cancelled media startup
  releases both ports and ends an already answered call.
- Rust and Python expose `packets_lost` and `concealed_frames` in voice
  session metadata. Use these counters in place of periodic Python logs.
- Each DTMF key press now has its own timestamp per call. An RTP peer can
  receive a sequence such as `11#` even before the first audio packet.

### Qwen Audio 4

- **Qwen Audio Live now runs `qwen-audio-4-live` by default.** Set
  `QwenLiveConfig.model` to `qwen-audio-3.1-live` to keep the earlier model.
  `model_name` returns the voice model that is configured.
- With version 4, set `backend_model` to `None` to do without hosted
  reasoning, `idle_timeout_s` for a standby billed at half the rate, and
  `delegation_policy` to say when the voice model asks for help. In Rust,
  `QwenLiveConfig.backend_model` is now an `Option<String>`.
- Recognize live speech and recordings with `QwenAudioSTTProvider`, in
  `roomkit_providers.stt.qwen_audio` or the new crate
  `roomkit-providers-qwen`. Recordings can name their speakers.
- Speak incremental text with `QwenAudioTTSProvider`, in
  `roomkit_providers.tts.qwen_audio`, in 33 voices or a cloned one.
- Clone a voice for Qwen Audio with `QwenVoiceLibrary`, in
  `roomkit_providers.tts.qwen_audio_library`. The service does not verify
  consent, so `consent_established` must be set first.
- `Qwen.available_models()` lists `qwen4-max`. This model counts its
  reasoning in `max_tokens`, so `QwenConfig` sets no bound by default for
  Qwen 4 models. Earlier models keep 1024.

### Speech recognition limited to a list of phrases

- `VoskSttProvider` in Rust and `VoskSTTProvider` in Python run
  [Vosk](crates/roomkit-providers-vosk/README.md) on CPU, with an application's own
  copy of the library and a small model. Give `phrases` to hear fixed commands and
  short answers, and nothing else, or leave them out for free speech. Python needs
  `roomkit-providers[vosk]`.

### Header values past ASCII

- Native providers now refuse a key or a configured header, such as OpenRouter's
  `app_name`, that holds a character past ASCII. They used to send it as UTF-8.
  The refusal comes before any request, as httpx's does for RoomKit's own
  providers.

## 0.33.0 — 2026-12-31

- Import `TeamsMember`, `ConversationReferenceStore` and
  `InMemoryConversationReferenceStore` from `roomkit_providers.teams`.
  An empty application store now receives the first conversation too.
- The Python and Rust Teams stores clear the cached email when the sender's
  directory ID changes in a conversation.
- Gemini raises the public `roomkit.VoiceConsentError` for rejected consent
  recordings even when the SDK's internal module layout changes.

## 0.32.0 — 2026-12-30

### Python messaging and configuration

- Run native Buzz relays with `roomkit_providers.buzz.agent.BuzzAgent`.
  Terminal relay errors survive shutdown. The runner waits for the source
  to release its connection before closing the kit.
- Telegram and Teams now keep application state out of outgoing messages.
  Telegram ignores non-object webhook updates and refuses calls after close.
- Read legacy SMS timestamps with their original offset through
  `roomkit_providers.sms.compat`. The standard SMS API continues to use UTC.
- Read computed delivery URLs and vLLM sampling and template options from
  the provider configurations. Invalid URL authorities are rejected without
  disclosing credentials, including on Azure chat and image endpoints.

## 0.31.1 — 2026-12-30

### Wake phrases that are heard more often

- `TinyAsrWakeWordDetector` hears more phrases, above all invented names such as
  "Nova", and wakes sooner. In 105 recordings of real voices it finds 100 names,
  up from 84. Similar phrases wake it more often: set `max_distance` to 0.0625
  where [that matters more](crates/roomkit-providers-tinyasr/README.md#compared-with-kroko).
- In Python, `TinyAsrWakeWordDetector.french(phrases)` finds the model that
  `roomkit-local-models download tinyasr-fr-de` installed. `directory` is optional.

## 0.31.0 — 2026-12-30

### Offline model discovery

- Rust and Python now use the catalogues in this repository for 14 chat
  clients and five image clients. Call `available_models()` on the provider
  class without a key or a network connection. SDK migrations also pick up
  the retirement of two Meta Contributor models and capability metadata
  for four Mistral 5 models.
- The optional Uzu engine uses a patched event stream reader that consumes
  the full UTF-8 byte order mark.

### Short-lived tokens for Gemini Live

- `GeminiLiveProvider` and `GeminiTranscribeProvider` accept a
  [short-lived token](crates/roomkit-providers-gemini/README.md#short-lived-tokens)
  in place of the API key, so that a phone can call Gemini without holding
  the key. Google refused these tokens before.

### Shared local models

- Python's [local model helpers](guide/python.md#local-model-files) and CLI
  now live in `roomkit_providers.local_models`. The catalogue and installer
  come from Rust. Sherpa-ONNX, Smart Turn and wake phrase configurations
  resolve cached files without importing the SDK's old registry. Existing
  downloads, named voices and custom Python model archives continue to work.

### Wake phrases for commercial use

- `TinyAsrWakeWordDetector` waits for French phrases chosen at run time, in Rust
  and Python, on [weights under the Apache License 2.0](crates/roomkit-providers-tinyasr/README.md).
  It replaces `SherpaOnnxWakeWordDetector` where the noncommercial Kroko weights
  cannot be used. It uses almost no CPU in silence and more during speech.
- `TinyAsrSttProvider` in Rust and `TinyAsrSTTProvider` in Python transcribe
  speech on CPU with the same engine.
- `roomkit-local-models download tinyasr-fr-de` installs the weights. The
  catalogue now accepts files compressed with gzip.

## 0.30.0 — 2026-12-29

### PostgreSQL and Redis connection ownership

- Native PostgreSQL and Redis providers accept connection settings and own
  the connections they open. Their imports and constructor options are unchanged.
- The RoomKit SDK can now load its compatibility adapters from this package
  when an application supplies an asyncpg pool or a redis.asyncio client.
  Keep the SDK import and install the matching RoomKit extra for this path.
  Closing a backend leaves the supplied pool or client open.
- PostgreSQL uses one schema definition for native connections and shared
  pools. Switching between these drivers requires no schema upgrade.

## 0.29.0 — 2026-12-29

### Python terminal consoles

- Install `roomkit-providers[console]` for the voice dashboard, Markdown,
  pinned CLI prompt, discussion screen and interactive choices. Import
  `RoomKitConsole`, `Choice`, `terminal_input` and `terminal_select` from
  `roomkit_providers.console`. The classic CLI still works with the base SDK.
- The interactive shell submits messages to the room selected by the caller
  even when a channel is shared. Failed commands log the exception type
  without the command arguments.
- The dashboard restores logging and releases hooks if startup fails.
  The SDK continues to own discussion actions, visibility and routing.

## 0.28.0 — 2026-12-28

### Conference calls, event sources and realtime voice in Python

- Use `LiveKitConferenceBackend`, `LiveKitConfig` and `VoicePublicationError`
  from `roomkit_providers.conference`. Install `roomkit-providers[livekit]`
  for calls. The Python adapter uses the LiveKit SDK and keeps the room,
  participant, track and bot audio APIs.
- Use `SSESource` and `WebSocketSource` from `roomkit_providers.sources`.
  Both retain custom parsers, rate limits and optional reconnects. SSE
  resumes from the last event ID. An invalid port no longer breaks the
  display of a source name.
- Use `WebSocketRealtimeTransport` from `roomkit_providers.voice` for
  PCM16 over binary or base64 JSON frames. Install
  `roomkit-providers[websocket]` for the WebSocket adapters.

Install with `python -m pip install 'roomkit-providers[livekit,websocket]==0.28.0'`.
Existing constructor arguments and the Rust workspace APIs are unchanged.

## 0.27.0 — 2026-12-28

### Python video avatars and browser streaming

- Import `MuseTalkAvatarProvider` and `WebSocketAvatarProvider` from
  `roomkit_providers.video`. Keep `AvatarProvider` and `MockAvatarProvider`
  in the RoomKit SDK.
- Use the `musetalk` extra with a local MuseTalk v1.5 checkout and weights.
  The adapter keeps PyTorch's loading policy, handles short PCM blocks and
  resamples input for Whisper. OpenCV builds without Haar detection use
  a center crop. Supply a centered portrait in that case.
- Use the `websocket-avatar` extra for remote animation. The HTTP and
  WebSocket endpoints keep the same reverse proxy prefix. The connection
  accepts RGB frames at the requested resolution.
- Import `WebSocketVideoBackend` and `mount_websocket_video` from the same
  package for browser video. Use the `websocket-video` extra for FastAPI.
  Invalid control messages leave the last valid dimensions intact.

## 0.26.0 — 2026-12-28

### Video filters and overlays in Python

- Import the filters, effects, renderers and `subtitle_overlay` from
  `roomkit_providers.video`. Configure the pipeline, overlay state and hooks
  with RoomKit. Each optional engine loads on use.
- Use the `local-video` extra for watermarks, effects, text and image
  overlays, `video-overlay` for Pillow tables, `mediapipe` for face touch
  detection and `yolo` for Ultralytics.
- Face touch sampling, confirmation and cooldowns are scoped to a camera
  session. Alternating cameras no longer share a frame counter.
- YOLO receives BGR arrays and preserves frame metadata when drawing boxes.
  Text colors now follow the RGB order of the output frame.

## 0.25.0 — 2026-12-28

### Continuous video capture in Python

- Use `roomkit_providers.video.LocalVideoBackend` with
  `roomkit-providers[local-video]` for an OpenCV webcam. Use
  `roomkit_providers.video.ScreenCaptureBackend` with
  `roomkit-providers[screen-capture]` for a monitor or region via MSS.
- Both sources keep the session clock and frame sequence across pauses.
  A read failure ends the session and notifies disconnect listeners once.
- Screen scaling honors fractional sizes. Change detection now samples all
  three color channels, including changes confined to green or blue.
- SDKs exposing `roomkit.video.VideoCallbackTasks` coordinate outstanding
  device notifications with shutdown. Older SDKs dispatch them independently.

## 0.24.0 — 2026-12-28

### Python video codecs and recorders

- Import `PyAVVideoDecoder`, `PyAVVideoEncoder`, `PyAVVideoResizer`,
  `PyAVVideoRecorder` and `PyAVMediaRecorder` from `roomkit_providers.video`.
  Install `roomkit-providers[video]` for PyAV and its FFmpeg libraries.
- Install `roomkit-providers[local-video]` for `OpenCVVideoRecorder`.
  Concurrent recordings of the same camera now get distinct file names.
- PyAV camera recordings reject playlists before writing media. Room
  recordings retain their single-file and encryption requirements.
- The SDK continues to define the pipeline stages, sessions, configuration
  and recording contracts. Rust applications keep using the native
  `roomkit-providers-ffmpeg` crate. Neither video extra is required for
  applications using other providers.

## 0.23.0 — 2026-12-27

### Realtime voice and avatars

- Rust and Python now support Rime Prism with continuous microphone input,
  acknowledged typed turns, tool round trips and playback truncation.
- The native PersonaPlex client streams Ogg Opus to a self-hosted server and
  finalizes captions after silence. Python applications can drop sphn.
- Install `roomkit-providers[anam]` for the Python WebRTC session and avatar
  adapters. Concurrent calls retain their individual microphone sample rates.
  Planar and interleaved stereo input now select the same channel.
  Anam also forwards user speech boundaries and transcripts, and waits for
  the SDK to send an interruption. Both SDK 0.12 and 0.17 were tested offline.
- The original Python clients remain available through the SDK's deprecated
  imports during migration. New applications should use the public
  `roomkit_providers.realtime.rime`, `roomkit_providers.realtime.personaplex`
  and `roomkit_providers.anam` modules.

## 0.22.0 — 2026-12-27

### Hosted voice agents

- Rust and Python now support [Deepgram Voice Agent and ElevenLabs Agents](guide/python.md#deepgram-voice-agent-and-elevenlabs-agents).
  Both clients deliver audio received during session setup and route client
  tools through RoomKit.
- Deepgram can change the prompt, tools and voice without losing the
  conversation. ElevenLabs supports signed connections, account voice
  discovery, client tool timeouts and a configurable end-of-response delay.
- Existing Python applications can keep their previous clients during
  migration. Import both the configuration and provider from the new module
  to use the native connection.

## 0.21.0 — 2026-12-27

### Realtime voice

- Rust and Python support [Grok Realtime and Qwen Audio Live](guide/python.md#grok-realtime-and-qwen-audio-live).
  Grok reports a final transcript per utterance. Qwen separates frontend
  tools from hosted reasoning and retains the last words at hangup.
- Standard Gemini Live accepts local voice activity boundaries, interruption
  handling and turn coverage. Duplex continues to require server VAD.
- The package carries the original Python clients for applications using
  deprecated RoomKit imports. The direct imports use the native clients.

## 0.20.0 — 2026-12-25

### Realtime voice

- Python applications can use [OpenAI Realtime and GPT-Live](guide/python.md#openai-realtime-and-gpt-live)
  through the native clients. Choose hosted or application reasoning for
  GPT-Live. Direct WebRTC signaling requires RoomKit 0.126.0 or newer.
- OpenAI Realtime supports parallel tool calls, image results, cancellation,
  8 kHz G.711 and 24 kHz PCM. Gemini Live supports speech sensitivity and
  silence settings. Both expose voice and model catalogs.
- The experimental local duplex provider is available in Python. MLX
  speech recognition also supports models without timestamps.

## 0.19.0 — 2026-12-25

### Browser calls

- Install `roomkit-providers[fastrtc]` for [WebRTC voice, video and realtime
  transports](guide/python.md#browser-calls). Import the adapters and FastAPI
  mount functions from `roomkit_providers.voice`. The headless FastRTC
  stream handlers are available in `roomkit_providers.webrtc`.

## 0.18.0 — 2026-12-25

### Messaging

- WhatsApp Personal can [report delivery and mark messages as read](guide/whatsapp-personal/python.md#delivery-and-read-receipts)
  with `delivery_receipts=True` and `source.mark_read(message)`. Until now,
  messages answered by an agent stayed unread. Both are off by default.
- WhatsApp Personal can treat private messages that waited offline for a
  limited time as live, with `offline_grace` in seconds. A host using
  `live_only=True` can then answer what it missed during a restart.

## 0.17.0 — 2026-12-25

### Voice transports

- Import [SIP, RTP, WebTransport, Twilio Media Streams and Buzz huddle
  adapters](guide/python.md#voice-transports) from `roomkit_providers.voice`.
  SIP and RTP include the video backend for combined calls. The SIP realtime
  transport shares the same call. The optional drivers stay outside the base
  installation.

### Local voice processing

- Rust applications can keep the voice nearest to the microphone with
  [Nearfield](crates/roomkit-providers-nearfield/README.md), on one CPU
  thread and without a voice sample. Download `nearfield-fast-v2.3.1` or
  `nearfield-best-v2.3` with `roomkit-local-models`.
- `AICousticsDenoiserProvider` now requires `aic-sdk` 4 and uses the
  `quail-vf-2.3-l-16khz` model by default. Earlier releases passed the audio
  through without filtering, because their calls matched no version of the
  SDK. If you set `model`, choose one published for SDK 4.

## 0.16.0 — 2026-12-25

- Python applications can import `LocalAudioBackend` and `LocalMicSource`
  from [`roomkit_providers.local_audio`](guide/python.md#local-microphone-and-speakers).
  The `local-audio` extra adds the optional sounddevice driver for shared
  microphone capture, wake-word replay, speaker playback and echo cancellation.

## 0.15.0 — 2026-12-25

### Local voice processing

- Python applications can identify enrolled speakers with
  `roomkit_providers.pipeline.diarization` and listen for French Kroko wake
  phrases with `roomkit_providers.pipeline.wake`. Both use the existing
  [`sherpa-pipeline` extra](guide/python.md#audio-pipeline).
- Removing a speaker also removes the cached voice embedding after the
  engine confirms removal. Diagnostic scores no longer include names.

### Messaging

- WhatsApp Personal uses a newer revision of its Rust client. It fixes the
  resending of group and private messages, read states after a long time
  offline and the handling of padded audio packets in calls. Opening a linked
  device adds a table to its database.

## 0.14.0 — 2026-12-24

### Audio processing

- Python applications can use WebRTC AGC2 and its peak limiter through
  `roomkit_providers.pipeline.agc.WebRTCAGCProvider`. Each input stream
  keeps its own gain history. The wheel includes the native implementation.
- Rust applications can depend on `roomkit-providers-agc` without bringing
  in audio device drivers. The existing import through
  `roomkit-providers-local-audio` with `webrtc-agc` still works.
- Eight Python adapters are now available under `roomkit_providers.pipeline`.
  They cover TEN-VAD and Silero, GTCRN and DPDFNet, WebRTC echo cancellation
  and noise suppression, Speex, RNNoise, ai|coustics and Smart Turn. See the
  [installation and import guide](guide/python.md#audio-pipeline).

## 0.13.0 — 2026-12-24

- Rust callers of Anthropic that replace their last message in every request,
  such as with a new picture of a screen, can leave it out of the prompt cache
  with `set_volatile_message`. The default does not change.

### Speech synthesis

- Gemini uses the Interactions API for files, streamed audio and two-speaker
  scripts. The native voice library validates recordings before upload and
  reports consent refusals separately. Import from `roomkit_providers.tts.gemini`
  and `roomkit_providers.tts.gemini_library`.

- Fish Audio supports HTTP rendering, live MessagePack text input,
  a searchable voice catalogue and scripts for up to four speakers.
  Import the Python classes from `roomkit_providers.tts.fish_audio`.

- Python can now use the Rust ElevenLabs and Gradium synthesizers.
  ElevenLabs attaches request IDs to the history of each session.
  Gradium supports the voice catalogue, synthesis settings, file and
  streaming output, full scripts, live dialogues and timed word events.
  The dialogue socket keeps responding while a listener plays buffered audio.

- Use Pocket voice exports and offline VITS, Kokoro or Kitten models from
  Python. They share the optional Sherpa-ONNX 2.0.4 runtime with STT.
  Pocket now takes a prepared model directory and named voice. Select the
  language and quantization when downloading the export.

- Grok and Rime can now stream audio while waiting for more text from
  Python. Grok supports complete files over HTTP and live text over a
  WebSocket. Rime supports Coda and Mist v3, per-call cancellation and a
  public voice catalogue.
- Azure Speech, Fluxions and Voxtral stream PCM through the Rust providers
  and Python bindings. Catch `roomkit.providers.ai.ProviderError` and check
  `status_code` and `retryable`. Voxtral exposes offline presets and a paged
  account catalogue. Fluxions refreshes a stale voice ID once on HTTP 404.

- The optional Python adapters for Qwen3-TTS and Vui Nano now live in
  `roomkit_providers.tts.qwen3` and `roomkit_providers.tts.vui`. Their
  `qwen-tts` and `vui` extras install the respective model runtimes. Vui
  needs Python 3.12. The base package does not install PyTorch.
- The `neutts` extra installs the Mini 1 runtime. Download weights separately.

- Python's `NeuTTSConfig` rejects unsupported settings, matching Rust.
  Replace Nano and Air backbone, codec, device and pre-buffer options with
  the [Mini 1 configuration](crates/roomkit-providers-neutts/README.md#python).
  Custom voices require a folder of Mini voice files.

## 0.12.0 — 2026-12-23

### Speech recognition

- [Gemini STT](guide/python.md#gemini-speech-recognition) adds live captions
  and recording transcription in Rust and Python. Recordings can include
  speaker turns and word timestamps. Explicit file paths above the inline
  limit use the Files API with automatic cleanup.

- [Azure MAI STT](guide/python.md#azure-mai-speech-recognition) streams PCM
  from Rust and Python and delivers any final transcript before reporting a
  microphone failure.

- [Rime STT](guide/python.md#rime-speech-recognition) supports 13 languages,
  optional language detection and revised hypotheses in Rust and Python.
  Python speech recognition errors now expose an optional `request_id`.

- [Voxtral STT](guide/python.md#voxtral-speech-recognition) defaults to Mini 3.1
  for files and realtime audio in Rust and Python. Live sessions can handle
  multiple turns, flush late words and label speakers. Both endpoints accept
  voice references and candidate languages. To keep 3.0, set both model IDs
  explicitly with the `-3-0` suffix. The `-3` aliases can change.

### WebRTC

- The Rust [WebRTC transport](crates/roomkit-providers-webrtc/README.md#video)
  carries VP8 or H.264 video beside Opus. `WebRtcVoiceBackend` works with
  `AudioVideoChannel`. Video is off until the host lists the accepted codecs
  in `WebRtcConfig::video_codecs`.
- A participant can [share a screen](crates/roomkit-providers-webrtc/README.md#screen-sharing)
  beside the camera. Enable `WebRtcConfig::screen_share` and pass
  `WebRtcVoiceBackend::screens()` to a separate `VideoChannel`.
- Relayed video [adapts its bitrate](crates/roomkit-providers-webrtc/README.md#bitrate-adaptation)
  to the slowest viewer's network. `WebRtcConnection::available_bitrate()`
  reports the estimate to services that encode their own video.
- Rust code that constructs `WebRtcConfig` with every field must add
  `video_codecs` and `screen_share` or use `..Default::default()`.
- The transport uses webrtc-rs 0.21.5.

### Local models

- [Qwen3-ASR](crates/roomkit-providers-sherpa-onnx/README.md#qwen3-asr)
  runs locally in the Rust and Python Sherpa-ONNX providers. Supply the
  three ONNX graphs and tokenizer directory. Each passage can use automatic
  language detection or its own language hint.
- Rust applications with exhaustive matches on `SherpaOnnxSttMode` must
  handle `Qwen3Asr`. Include `conv_frontend` and `tokenizer` in explicit
  `SherpaOnnxSttOptions` literals or use `..Default::default()`.
- [Managed llama.cpp](crates/roomkit-providers-llamacpp/README.md) installs v1.2.0
  (build b13368) and loads newer architectures such as Qwen4-35B-A3B. Glimmer 1.5
  uses b13656 for its updated tool-call parser. Upstream no longer ships Intel Mac
  archives, so `macos-x64` stays on b12359. Set `binary` to use another build there.
- `LlamaCppConfig.max_tokens` defaults to 4096 in Rust and Python, up from 1024.
  Reasoning counts against the limit and could use it all before the answer.

## 0.11.0 — 2026-12-23

### Speech recognition

- Python can use [Sherpa-ONNX STT](guide/python.md#sherpa-onnx-speech-recognition)
  through the Rust provider. Install `roomkit-providers[sherpa-onnx]` for
  CPU recognition or use the upstream 2.0.4 CUDA wheel with the base package.
- Rust and Python support local streaming transducers, Parakeet TDT,
  Whisper and Moonshine v2. Select trusted local files or use
  `SherpaOnnxSTTConfig.from_local_model` in Python. The existing Rust
  streaming constructor continues to verify SHA-256 digests.
- The Rust workspace and Python STT use the Sherpa-ONNX 2.0.4 C ABI.
  Upgrade all stages sharing this runtime together. Legacy Piper voices
  that depend on built-in eSpeak can return empty audio with Sherpa 2.
  The separate Phonon provider supports local synthesis.

## 0.10.0 — 2026-12-22

### Speech recognition

- Python can use [Gradium STT](guide/python.md#gradium-speech-recognition)
  through the Rust client for recorded PCM and live conversations. Both
  languages support an input buffer, extra setup options and a timeout.
  Rust code that constructs `GradiumSttConfig` with a struct literal can
  use `..GradiumSttConfig::new(key)` to initialize the new fields.
- The recognizer connects on the first mono PCM16 block by default and
  confirms each turn after three consecutive inactivity predictions above
  0.5 and the server's acknowledgement. A refused WebSocket handshake
  preserves the HTTP status and retryability in Python's `STTError`.

### Language models

- Anthropic accepts a limit of one tool call per answer, request by request,
  through `set_single_tool_call` in Rust.

## 0.9.0 — 2026-12-22

### Speech recognition

- [Deepgram STT](guide/python.md#deepgram-speech-recognition) accepts the
  RoomKit Nova settings in Python, including Nova-2 by default, endpointing,
  privacy options and speaker segments. Existing Nova-3 and Flux model pins
  continue to work. Unknown configuration keywords now raise a validation error.
- Nova accepts remote HTTP and HTTPS recordings as well as PCM16. Deepgram
  fetches remote recordings. HTTP and WebSocket refusals preserve status and
  retryability in `STTError` without exposing the request URL or response body.

### Speech synthesis

- Gemini uses the Interactions API for files, streamed audio and two-speaker
  scripts. The native voice library validates recordings before upload and
  reports consent refusals separately. Import from `roomkit_providers.tts.gemini`
  and `roomkit_providers.tts.gemini_library`.

- [NeuTTS Mini](crates/roomkit-providers-neutts/README.md) speaks nine
  languages on this machine from Rust and Python. It opens the library of
  Neuphonic's `neutts` package and a model you download yourself. Both are
  under a license that limits commercial use, and neither is in the wheel.

## 0.8.0 — 2026-12-22

### Speech recognition

- Python speech providers now preserve confidence, language, word timing,
  speech boundaries and speaker segments in both batch and live results.
- Meta accepts inline WAV clips and 8, 16 or 32-bit PCM frames in Python.
  Resampling in both languages keeps the original clip duration, including
  audio delivered in short chunks.
- Catch `roomkit_providers.stt.STTError` to inspect HTTP status,
  service codes and retryability. Service diagnostics omit private response
  text and credentials. Check language hints with `MetaSttConfig.supported_languages()`.
- If a microphone fails, the Python stream delivers any final transcription
  of accepted audio before raising the original microphone error.

## 0.7.0 — 2026-12-22

### Storage, coordination and telemetry

- Export OpenTelemetry spans and metrics from Python and profile Rust and
  Python CPU work with Pyroscope. Both Python integrations are optional.
- Use `RedisTurnBackend`, `RedisDeliveryBackend`, `RedisStatusBackend` and
  `RedisRealtimeBackend` from Python with a Redis URL. The SDK imports
  still support shared Python clients. The Rust crate now implements
  the delivery, status and realtime contracts alongside distributed turns.
  After a response timeout the next command uses a fresh connection.
- Coordinate PostgreSQL room locks across Python and Rust with
  `roomkit_providers.store.PostgresAdvisoryLockManager` and an SDK providing
  `roomkit.track_host_room_lock`. Index and search documents by room with
  `roomkit_providers.knowledge.PostgresKnowledgeSource`. Both providers own
  their pools and accept a PostgreSQL URL or `PG*` settings.
- Use `roomkit_providers.store.PostgresStore` from Python with a PostgreSQL
  URL or `PG*` settings and an SDK providing `roomkit.store.written`.
  Keep the SDK import when sharing an asyncpg pool.
- Use the native SQLite conversation store from Python with
  `roomkit_providers.store.SQLiteStore` and an SDK providing
  `roomkit.store.written`. SQLite thread summaries now retain microseconds.
- Rust SQLite and PostgreSQL stores now share voice delivery reservations
  with Python. Concurrent attempts for the same key have one owner. A retry
  requires matching content and an explicit retryable failure before submission.

### Packaging, model catalogue and HTTP

- The Anthropic catalogue includes Claude Opus 5.6 and Sonnet 5.6 with
  cache pricing.
- The Python package has a wheel for Linux arm64 (glibc 2.34 or later). It runs
  on any 64-bit Armv8 CPU, a Raspberry Pi 4 included, and needs no compiler.
- A timeout met by an application's own HTTP transport reads
  `Request timed out.`, as the native client's does, before the answer or
  while its body is read. `HttpTransportError` gains `TimedOut` in Rust.
- A failure no longer shows a key that a server sent back with the escapes of
  a JSON string, such as `\u002d` or `\/`. The token of an application's
  token source is also removed where a body is not valid UTF-8.

## 0.6.0 — 2026-12-21

- Send WhatsApp messages through Twilio with `TwilioWhatsApp` in Rust and
  Python. Both sender and recipient accept numbers with or without the
  WhatsApp prefix. The webhook reader preserves the inbound address.
- `WebhookHttp::with_transport` in Rust and `WebhookHTTP(transport=...)`
  in Python support application-controlled HTTP delivery, including
  signed requests. The Python client does not follow redirects.
- OpenAI, Gemini, Jev and System One classifiers now handle caller-owned
  Python clients in this package. Closing a classifier leaves the client open.

## 0.5.0 — 2026-12-20

- Azure OpenAI supports image generation and editing by deployment name.
- OpenAI and Gemini can describe individual frames and return structured
  descriptions in Rust and Python. Gemini remembers when a model rejects
  its automatic thinking budget.
- All six image clients and both vision clients support trusted host HTTP
  transports. Concurrent images retain independent progress and billing
  outcomes. Older SDK configurations inherit newly added optional defaults.
- OpenAI Responses accepts strict function schemas per request through
  `set_strict_tools` and honors positive output token limits.
- The local MLX Audio worker drops the OpenAI and TypeSafe API keys from its environment.

## 0.4.0 — 2026-12-20

- OpenAI and eleven compatible chat clients accept an optional HTTP
  transport. Use `with_transport` in Rust and `transport=` in Python.
  Streaming, retries and model listings use the supplied transport.
  Python transports run on the caller's event loop. A policy refusal
  stops delivery without a direct connection.
- PolarGrid now exposes the offline region list and the connected edge
  of the current client in Python, matching Rust.
- Reject malformed bearer tokens before dispatch. OpenAI usage counts
  decimal strings in the declared cache write detail.
- Gemini preserves the error status and retryability when a successful
  HTTP response carries a stream error. Invalid numeric bounds in tool
  declarations fail before the request and identify the affected tool.

## 0.3.1 — 2026-12-20

- The Mistral catalogue now resolves `mistral-large-latest` to Large 4
  for display, context length and pricing, matching the Python SDK.
- Mistral chat preserves the status and retryability of errors sent inside
  an HTTP 200 event stream, including overloads reported with code 503.
- The Rust workspace now requires Rust 1.94.1 or later. Amazon Bedrock
  uses AWS SDK 1.161.0, matching the Python extension and removing the
  indirect dependency on the unmaintained `pin-utils` crate.

## 0.3.0 — 2026-12-20

### Installation and compatibility

- Python providers load their own configuration classes without importing
  the SDK's vendor modules. You can still pass a matching SDK configuration
  instance. Classifiers load SDK adapters only for explicitly supplied clients.
- Rust uses RoomKit 0.5.0. The optional [console provider](crates/roomkit-providers-console/README.md)
  adds interactive Markdown chat and a room-scoped voice dashboard.
- The [examples](https://github.com/roomkit-live/roomkit-examples) now live in
  the shared catalogue. Clone it next to this repository to run them.

### Chat and model discovery

- [Vercel AI Gateway and Amazon Bedrock Runtime](guide/python.md#amazon-ergo-on-vercel-and-bedrock)
  join the Rust and Python chat providers with Amazon Ergo 1.0 profiles,
  streaming, tool calls and renewable bearer tokens.
- [Gemini Helium](crates/roomkit-providers-gemini/README.md) joins the Gemini
  catalogue with pricing, a 1M-token context window and all five reasoning levels.
- [Mistral 5 Nano and Flash](guide/python.md#mistral-5) join the offline catalogue
  with their versioned aliases, prices, vision support and reasoning floor.
- Chat model discovery retains more server metadata for newly released and
  locally hosted models, including context limits and vision support where
  reported. Existing account filters and offline catalogues still apply.
- [Meta Muse](crates/roomkit-providers-meta/README.md) adds Ember 1.1 pricing and
  drops retired Spark Contributor IDs from discovery. The hosted chat and image
  defaults remain Spark 1.3 and Image 1.0.
- Rust and Python support local Glimmer 1.5 through Muse Inference and a compatible
  llama.cpp build. Muse Image 2.0 accepts exact sizes and Files API references.

### Voice and realtime sessions

- [Voice integrations](guide/voice-updates.md) add Inworld STT 1.5, Soniox Omnio,
  local Fish Audio and standalone turn detection, the AssemblyAI Gemma 4 31B
  preset, ElevenLabs voice checks, Voice Design v4, Dubbing v2.5 and Lipsync.
- Rust routes pinned Deepgram Flux 1.0 and 1.5 through v2 and preserves multilingual
  hints. Python exposes Flux and Nova-3 through the native recognizer.
- Rust adds Voxtral file and realtime transcription and streaming speech synthesis.
- [ZONOS3 Mini](crates/roomkit-providers-zonos/README.md) adds live voice discovery,
  streaming speech and WAV clips to Rust and Python through a local v2 server.
- [Amazon Nova 2.5 Sonic](crates/roomkit-providers-bedrock/README.md) joins
  RoomKit's Rust and Python speech-to-speech providers with bidirectional
  audio, transcripts, interruptions and function calls on Bedrock Runtime.
- [Muse Realtime Voice](crates/roomkit-providers-meta/README.md#muse-realtime-voice)
  supports 24 kHz speech-to-speech calls in Rust and Python, with transcripts,
  interruptions, local or server turn detection and optional delegation to
  RoomKit or a hosted Muse model. Try `gpt_live --serve-meta` with `META_API_KEY`.
- [GPT-Live 1.2 audio](crates/roomkit-providers-openai/README.md#gpt-live-reply-timing-and-caller-audio)
  adds ten voices and configurable reply timing to the Rust OpenAI provider.
- The GPT-Live catalogue reports Tanyang as male and Bailin as female.
- Rust realtime providers release a lost connection before notifying subscribers.
  A subscriber that reconnects immediately keeps the session transport.
- [AudioTelemetry](crates/roomkit-providers-audio-telemetry/README.md) sends a selected PCM
  track to a live HTTP audio/L16 receiver from Rust or Python. The sender uses
  a bounded queue and leaves the call independent of the receiver.

### Video and media

- `MetaMedia` submits and resumes Video 2.0 renders, downloads MP4s, and streams
  multimedia answers and SAM 3.1 segmentation records. Realtime voice accepts
  prior turns and hosted reasoning instructions. Python exposes the native
  streaming and batch `MetaSttProvider`.
- [WhatsApp Personal video](guide/whatsapp-personal/python.md#direct-video-calls)
  adds incoming and outgoing one-to-one calls with H.264 and Opus. Python's
  `WhatsAppVideoBackend` shares one RoomKit call between audio and video.
  The existing voice backend continues to ignore video offers.
- `OpenAILiveProvider::negotiate_webrtc` accepts direct caller offers for
  [GPT-Live 1.2 camera input](crates/roomkit-providers-openai/README.md#direct-gpt-live-camera-input).
- The Rust GPT-Live adapter reads validated WebRTC answers through the SDK accessors.
- LiveKit supplies packed RGB24 frames to vision providers.
- Rust adds `CensorVideoFilter` and `WatermarkFilter`. The webcam example
  accepts `--censor LABEL` and `--watermark TEXT`.
- Rust gains native text, image and table overlays. The room recorder example
  can preview and record live subtitles from local speech recognition.

### Messaging and webhook fixes

- Split MMS diagnostics keep the vendor and operation while omitting phone
  numbers and the correlation key during buffering, merging and both timeout paths.
- The Python HTTP webhook reader preserves large integers in metadata
  and in the original JSON request. Editing either copy leaves the other intact.
- The Python Teams webhook reader keeps the original activity in
  `raw_payload`, including large integers in attachments.
- Python RCS webhook readers keep large integers intact in the original payload.
- Telegram's Python readers preserve original webhook and edited message data,
  including large integers in file metadata and formatting entities.
- Python Messenger webhooks preserve exact event payloads, recipient IDs and timestamps
  for each text message, including integers beyond 64 bits.

## 0.2.0 — 2026-12-18

### Python and Rust

- [Apple Vision OCR](guide/python.md#apple-vision-ocr) reads selected RGB frames
  locally on macOS. It returns the text, confidence scores and pixel coordinates
  for each block. The Python adapter shares the Rust session and requires the
  Xcode command line tools.
- Realtime sessions stop reading when the callback queue fills. If another
  event waits 20 seconds for a slot, the session reports `connection_closed`.
  Pending callbacks have up to five seconds to drain on disconnect. A failed
  reconnect no longer cancels the same tool twice.
- Gemini Live retains the latest 500 microphone blocks and up to 64 other
  commands during reconnection. Excess commands return an explicit error.
- OpenAI Realtime redacts API keys echoed in server errors. OpenAI Realtime
  and Fish Audio close rejected WebSocket sessions cleanly.
- Python Realtime delivers provider errors in order behind queued audio.
  A burst that exhausts the error reserve produces `notification_overflow`
  while preserving the final disconnect error.
- Managed llama.cpp chat opens a fresh connection for each request so a tool
  result can follow a closing stream immediately.

### Rust workspace

- Gradium synthesizes two or three speakers from a script or streamed lines.
  Request a WAV, a streaming mix, or speaker tracks and timed words.
- `roomkit-providers-ffmpeg` decodes H.264, VP8, VP9 and AV1, scales raw frames
  and encodes H.264 in process. `FfmpegVideoRecorder` writes an MP4 per video
  session with optional NVENC, CPU fallback and recording encryption.
- `FfmpegMediaRecorder` records audio, video and shared screens on a common
  clock. The `room_media_recorder` example verifies both streams in the MP4.
- The webcam example supports local face tracking and blurring with YuNet.
  The voice example answers questions about how many people are in view
  with `--webcam-people`.
- Concurrent PostgreSQL initializations on cloned stores preserve the first
  installed connection pool and its query cancellation settings.

## 0.1.0 — 2026-12-17

This is the first stable Python release. Install it with
`python -m pip install --upgrade roomkit-providers`.

- [Gemini Live in Python](guide/python.md#gemini-live-voice) supports
  `gemini-live-1` and `gemini-live-duplex-1`. Import `GeminiLiveConfig` and
  `GeminiLiveProvider` from `roomkit_providers.realtime.gemini`. The package
  includes NumPy for audio level measurements in RoomKit voice channels.

- The Rust provider can run [Gemini Live Duplex 1](crates/roomkit-providers-gemini/README.md#gemini-live-duplex-1)
  with simultaneous microphone and speaker audio, overlapping transcripts and
  asynchronous tools. Set `GEMINI_LIVE_MODEL=gemini-live-duplex-1` in the browser example.

- The Rust [Gemini Live provider](crates/roomkit-providers-gemini/README.md#gemini-live-voice)
  supports `gemini-live-1` with labeled assistant history, silent text and
  photos during calls, and a breakdown of cached tokens by modality.

- Rust and Python can use [Fish Audio Realtime](crates/roomkit-providers-fish-audio/README.md)
  with RoomKit's voice channel. The hosted `realtime-1-mini` model supports
  speech, transcripts, interruptions and function tools. Try `--serve-fish`
  in the browser example.

- The Rust ONNX video filter can now track individual objects across frames. Use `--track` in the webcam example to see numbered boxes and receive one `object_track` event per new track.

- The Rust [ONNX object detector](crates/roomkit-providers-object-detection/README.md) adds YOLO26n and RF-DETR Nano presets to the webcam preview and emits category appearances through RoomKit.

## 0.1.0a4 — 2026-12-16

- WhatsApp Personal can [answer incoming audio calls](guide/whatsapp-personal/python.md#incoming-audio-calls)
  on a running text connection. Authorize the caller returned by `poll_incoming`
  before calling `answer`. Direct audio calls marked as joinable are supported.
  Other linked devices can still answer ignored calls.

- Rust's `voice_channel --webcam-stream` analyzes the live camera locally
  every two seconds by default. The assistant can request the latest
  description with `describe_webcam`. Set `VISION_INTERVAL_MS` to change
  the sampling interval or `VISION_TRACE_TEXT=1` to log views with `--profile`.

- WhatsApp Personal supports [outgoing private voice notes](guide/whatsapp-personal/python.md#send-a-private-voice-note).
  Use `send_voice_note` for mono PCM16LE and `send_recording` to show when a
  reply is being recorded. The linked session handles Ogg Opus encoding,
  encrypted upload and the server acknowledgement.

- WhatsApp Personal can [react to a live incoming private message](guide/whatsapp-personal/python.md#private-reactions)
  with `react_to_private` and remove the reaction by passing an empty emoji.

- WhatsApp Personal adds [incoming private photos and voice notes](guide/whatsapp-personal/python.md#private-attachments).
  Enable `private_media` separately from groups and explicitly request each
  download after authorizing the sender.

- The Rust `voice_channel --webcam` example now takes photos with RoomKit
  Tools' `camera_capture`. It passes camera errors to the assistant so it
  can explain when another application has the camera open. Linux requires
  FFmpeg on `PATH`.

- The Rust voice channel now groups model fragments into sentences even
  without a hook or sentence limit. This removes pauses between words with
  sentence-based TTS. Native streaming providers receive those sentences on
  one stream per reply.

- [transcribe.cpp](crates/roomkit-providers-transcribe-cpp/README.md) runs
  Cohere Transcribe 2 and Nano GGUFs in process in Rust and Python. Builds
  include CPU support, Metal on Apple silicon and optional Vulkan on Linux
  and Windows. The Rust headset example accepts `STT_PROVIDER=transcribe-cpp`.

- Phonon, Pocket TTS, Sherpa-ONNX and llama.cpp now opt into RoomKit's
  sentence synthesis. The voice channel uses its approved sentences once
  and can wait for the whole reply with `TtsMode::Batch`. Applications
  passing raw tokens directly can still call `synthesize_stream_input`.
  The Python Phonon bridge exposes both speech capabilities and preserves
  streaming for RoomKit versions predating `tts_mode`.

- [WhatsApp Personal](guide/whatsapp-personal/python.md#unlink-a-device)
  can revoke a companion device with `await device.unlink()`. A separate
  local reset is available when WhatsApp cannot confirm removal.

- [WhatsApp Personal](guide/whatsapp-personal/python.md#group-texts) lists
  groups and fetches membership details on demand. Group texts expose
  native mentions and quoted message IDs. Use `source.reply_text(message, body)`
  to quote a recent text in its original group. With `groups=True`, opt in
  to `own_group_messages=True` to also receive texts sent to groups from
  your phone or another linked device. Group sources can react to a recent
  message using `source.react_to_group(message, emoji)`.

- [Group attachments](guide/whatsapp-personal/python.md#group-attachments)
  allow an opted-in listener to fetch and verify a specific photo or voice
  note on demand. Audio is decoded into mono 16 kHz PCM16LE.

- Rust's [llama.cpp provider](crates/roomkit-providers-llamacpp/README.md)
  can analyze RGB and BGR frames through RoomKit's `VisionProvider`.
  The `voice_channel --webcam` example lets a voice agent request a fresh
  image from a local camera.

- [MLX](crates/roomkit-providers-mlx/README.md) runs Nemotron 3.5 Decision
  locally on Apple silicon in Rust and Python. Set `CLASSIFIER=mlx` in the
  decision and voice examples to use a local checkpoint.

- Rust applications can now capture a [local webcam](crates/roomkit-providers-local-video/README.md)
  through `VideoChannel` and preview the processed frames in the `webcam` example.

- Rust and Python support Gemini Decision 2, OpenAI Decisions and System One
  servers, including NVIDIA Nemotron 3.5 Decision. Python also exposes the
  Rust Jev and llama.cpp classifiers. Rust adds a schema-based LLM classifier.
  Both voice examples accept the same `CLASSIFIER` settings.

- Python applications can now manage Mirai checkpoints with
  `Uzu.managed_models()`, `install_model()` and `remove_model()`. Import
  `ManagedModel` from `roomkit_providers.llm.uzu` to annotate catalogue entries.
  Transfers report byte counts and can be cancelled and resumed. Set
  `UzuConfig(download_missing=False)` to require explicit installation.
  `prepare_model()` loads the selected model and returns its capabilities
  before the first turn.

- [MLX Audio](crates/roomkit-providers-mlx-audio/README.md) runs Cohere
  Transcribe 2 and Nano locally on Apple silicon. The Rust and Python STT
  providers share a persistent worker and support per-call language selection.

## 0.1.0a3 — 2026-12-15

- WhatsApp Personal uses known linked identifiers for typing updates on
  accounts that use them for direct messages. The `--typing-test` example
  reports the address type used for each update. Use it to check
  the indicator. Choose `TYPE` for signals alone or `SEND` to bracket the
  test with `START` and `END` messages.

- WhatsApp Personal sources now return a local write status from
  `send_typing`. This helps diagnose missing typing indicators without
  changing account presence or recording message text.

- WhatsApp Personal renders RoomKit `RichContent.buttons` and `quick_replies`
  as native reply and web link buttons in direct chats. The first matching
  reply returns the saved label, callback data and original message ID.
  Links open on the recipient's device without triggering a reply.

## 0.1.0a2 — 2026-12-15

- [Phonon](crates/roomkit-providers-phonon/README.md) synthesizes local speech
  in Rust and Python with the same cached models as RoomKit Assistant. The
  voice channel example accepts `TTS_PROVIDER=phonon` and can write a sample
  without opening the microphone.

- WhatsApp Personal sources can signal typing with `send_typing`. Self-chat
  sources can also react to notes and ask a single-choice question. A
  verified vote comes back with the selected label and the original poll ID.

- WhatsApp Personal can receive notes sent to yourself from another device
  on the same account. Enable `self_chat=True` on the source or run the
  [example](guide/whatsapp-personal/python.md#receive-private-texts) with
  `--listen --self-chat` to test on one phone.
  `WhatsAppDevice.clear_contacts()` releases a conversation's contact list
  without interrupting the listener.

- WhatsApp Personal exposes the offline delivery flag on incoming texts.
  Set `live_only=True` on `WhatsAppPersonalSourceProvider` to skip pending
  deliveries during login and reconnects. The [standalone listener](guide/whatsapp-personal/python.md#receive-private-texts)
  can receive private texts without sending a message or running an agent.

## 0.1.0a1 — 2026-12-15

The first Python alpha packages AI, messaging and voice providers in one
`roomkit-providers` distribution. The Rust workspace changes below describe
the source used for this release. The Rust crates remain unpublished.

- Import WhatsApp Personal from `roomkit_providers.whatsapp.personal`. The Python package requires RoomKit 0.123 or newer and includes QR support through Segno. Building the extension requires Rust 1.95 or newer, or 1.98 on Apple Silicon for Uzu.

- [WhatsApp Personal](guide/whatsapp-personal/python.md#text-in-roomkit) can now send and receive private text in RoomKit and optionally handle groups. The text source shares its linked device with calls and contact lookups. Sends wait for the matching server acknowledgement. RoomKit Assistant can also send one private text with `WhatsAppDevice.send_text` without starting the source.

- The OpenAI catalogues now match RoomKit's. They add `gpt-6.3-astra` and mark `gpt-image-2` as deprecated. The lists no longer include `gpt-5`, `gpt-5-mini`, `gpt-5-nano`, `o3`, `o3-pro`, `gpt-image-1`, `gpt-image-1-mini`, `gpt-image-1.5` or `chatgpt-image-latest`.

- The experimental [WhatsApp Personal provider](crates/roomkit-providers-whatsapp-personal/README.md) lets RoomKit Assistant link a device by QR code, search contacts and make individual audio calls. The Rust crate shares the workspace RTC dependencies with WebRTC. The [Python API](guide/whatsapp-personal/python.md) ships in the shared `roomkit-providers` extension.

- Rust applications can connect a `ConferenceChannel` to LiveKit. The [provider guide](crates/roomkit-providers-livekit/README.md) covers credentials, participant permissions and a two-client audio check.

- The local audio backend can lower the other applications while a session lasts (RoomKit's audio focus, RFC §12.13): `LocalAudioOptions::audio_focus` is requested under each session's id before its capture starts, and abandoned at its disconnect, when opening it failed, and at the backend's close. A lowering that fails fails no session. Without a focus nothing is lowered.

- The Python OpenAI configuration takes RoomKit's new members: `api` (`"chat_completions"` or `"responses"`), `token_source` and `tool_namespace`, with RoomKit's defaults and refusals, and `api_key` may be left out beside a `token_source`. `api="responses"` runs OpenAI's Responses API through the Rust provider, its tools declared under `tool_namespace`. A `token_source`, an async callable, is asked on the loop of the call before each request and each retry; one that raises or returns no token fails the request before anything is sent, as RoomKit's provider does, and the key is never sent in its place. The configurations of the other vendors on OpenAI's wire take the same members, as RoomKit's do, but their providers speak Chat Completions with their key: they refuse `api="responses"` and a `token_source` when built.

- The OpenAI provider states the most tools OpenAI accepts in one request, 128 on Chat Completions and Responses alike, through RoomKit's `AiProvider::max_tools`. RoomKit then runs a turn with more tools under Tool Search, even with `tool_search` off, rather than send a request OpenAI refuses with "array too long". Behind another base URL, and for the other vendors' providers, no maximum is stated.

- An event the application reports reaches the realtime models with RoomKit's event intent. GPT-Live relays it in its own words as a commentary append, or keeps it as a thinking append when it is silent, never as an instruction that lasts. OpenAI Realtime and Gemini Live take it as a system text, its marking saying what it is.

- A tool that returns a screenshot can now be read by the voice model. With hosted reasoning, GPT-Live sends the images to the backend model in the function's output. Gemini Live 3.8 sends each image as part of the function response. Only images given as `data:` URIs reach Gemini; any other image is replaced by an `[image]` mark in the text.

- In `voice_channel`, `DEBUG_TAPS_DIR` also saves a separate WAV for each completed segment when using a local VAD.

- The local audio backend can record the original microphone and its aligned speaker reference alongside the echo-cancelled microphone. Enable WAV capture in `voice_channel` with `DEBUG_TAPS_DIR` while using WebRTC AEC.

- Update Uzu to 0.7.12. It keeps weights in a new layout: on first use it deletes the models that Uzu 0.7.10 and earlier stored under `models/mirai` in the cache, and downloads the selected one again. Room checkpoints saved by the earlier engine are ignored and the conversation is processed again. Models are selected by repository ID alone, such as `trymirai/Qwen4-35B-A3B-M`. In Rust, `remove_model` now fails while a session has the model loaded.

- A Gemini Live call no longer ends after ten to fifteen minutes. The provider resumes the session over a new connection when Google ends one, and Google compresses the context of a long call. Microphone audio captured in between is kept. When a call does end on a failure, the words already transcribed are finalized first.

- `SqliteStore::with_secure_delete` erases the text of deleted rooms and messages from the file and its write-ahead log. SQLite otherwise leaves it readable there.

- Closing a `SqliteStore` that was read from no longer leaves its write-ahead log beside the file.

- Gemini Live now receives a shared photo and its question in the active voice session. Users can ask about the photo before sending it or follow up aloud.

- With a canceller on the local audio backend, the assistant no longer hears itself for two to three seconds after the microphone is unmuted, or after the application falls behind the devices. The canceller now runs while the microphone is muted, gated or half-duplex, and a dropped block no longer shifts the echo from its reference.

- `roomkit-providers-local-models` finds and downloads the local models of the speech providers, without Python. The `roomkit-local-models` program does the same from a terminal. Both use RoomKit's model directory, so a model already downloaded with Python is found.

- `LiveDelegationPolicy` tells the GPT-Live model what its backend can do and when to delegate. Without it, the model could announce actions that it never handed over.

- The WebRTC acoustic echo canceller advertises per-stream bypass. A second microphone session can keep its filter active when the first stops playback.

- The local audio backend reports native echo cancellation when a capture canceller is configured.

- `SherpaOnnxWakeWordDetector` waits for French phrases chosen at run time, without training. The new `wake_word` example listens locally, opens a GPT-Live call when it hears the phrase, and can play music on Spotify through an MCP server.

- On macOS, opening a local microphone no longer changes its sample rate for the whole system, which silenced the microphone of other applications. A shared microphone stays open from `start` to `stop`: one that fails, is unplugged or stops delivering audio is reopened by itself.

- The headset example can attenuate synthesized speech and save a before-and-after Pocket TTS sample.

- On Anthropic's own endpoint, a turn whose tools or history change between two rounds no longer ends in a 400 on a recent Claude model, which binds a block of reasoning to what comes before it: the Anthropic provider asks the API to drop such a block (`thinking.block_binding`), and the turn goes on without that reasoning. Claude Sonnet 5.5 and Haiku 5.5 take no such option with reasoning off. An `anthropic-beta` of the configuration is kept beside the one this needs.

- The Anthropic provider no longer gets a 400 after a held tool is called with invalid arguments, or after a failed tool result that holds an image: the error flag is sent on a result's text alone, and what the result could not carry follows it, named `[Error of <tool>]`, a failure with no message included.

- Gemini Live exposes replaceable microphone captions in Rust. Applications can enable a separately billed Gemini Transcribe stream to preview words while the user is speaking.

- Rust and Python voice channels can now use local Parakeet Multitalker TDT to transcribe overlapping speakers after each VAD passage. The microphone example supports this mode with `VOICE_DIARIZATION=parakeet`.

- The WebRTC voice backend connects browsers to realtime and cascaded voice channels over Opus. The GPT-Live browser example supports WebRTC with its offline echo or a live model.

- The local diarization example marks overlapping voices on the microphone timeline and can transcribe a mixed WAV per speaker with Parakeet Multitalker TDT.

- The Meta crate exports the Muse chat, vision and image providers alongside its STT provider. The headset can use Muse for conversation and background reasoning independently.

- The diarization example shows live provisional captions and can time partial and final transcripts with `--diarization --profile`.

- The Rust Meta Muse STT provider transcribes live and recorded audio. The headset example can show which speaker said each phrase on a shared microphone.

- The Rust headset example supports optional English and French backchannel detection during playback.

- The Rust llama.cpp provider supports realtime transcription and System One decisions. Drama 3 speech can reuse a reference speaker across the greeting and streamed replies.

- Update Uzu to 0.7.10. Linux source builds can opt into its experimental Vulkan backend.
- The Rust voice channel can use existing llama.cpp HTTP servers for conversation and streaming speech. Each endpoint is configured independently.

- Uzu accepts image attachments and tool screenshots for vision-capable Mirai checkpoints and reports image support per model.
- Uzu honors an explicit context window, including the full Qwen4-35B-A3B-M window when its bundled speculative decoder has a smaller limit.

### Fixed

- Uzu forwards complete tool calls to RoomKit for catalogue lookup and permission checks, including MCP tools whose schemas are deferred behind tool search.

- The headset conversation model now gives connected explanations when the caller asks about a topic and keeps greetings brief.

- The headset example registers its caller and configures System One for a one-to-one conversation. Greetings and direct questions can start a spoken reply without the assistant’s name.

- Uzu reuses the conversation cache after a generated tool call when RoomKit sends back the typed arguments, such as a numeric timeout.

- The local voice example keeps real tool calls in conversation history, isolates returned task results and filters inline reasoning tags before synthesis. Its profiler distinguishes model latency from background result playback. The weather tool groups temperatures, precipitation and sky conditions by local forecast date and accepts a requested period.

- The Postgres store refuses an event index its `INTEGER` column cannot
  take as RoomKit's Python store does (RMK-2576), with `StoreError::Value`
  in its words, never the value: an add, which fails in its observe of the
  room's next index before its insert, "an event holds a value the
  database refuses (22000)"; a rewrite (`update_event`, a change's target,
  `write_change_target`), "an event's index holds a value the database
  refuses (22000)", or "an event holds …" at the column's last index, whose
  next one the observe after the rewrite cannot write. They failed with
  `StoreError::Unavailable("an index is out of range")`, a class a caller
  may retry. Nothing is written.

- The SQLite and Postgres stores refuse every record holding the character
  U+0000 in one of its texts, as RoomKit's Python stores refuse it
  (RMK-2564): a room, its metadata patch and its private state, a
  participant, a binding, an identity and its address, a verification and
  its request, a task, an observation and a read marker. The SQLite store
  kept it; the Postgres store refused it in its driver's words, and not
  at all in a compare-and-set whose compare failed. Each write now fails
  with `StoreError::Value` naming the record and its member, never the
  value, before anything is read or written, through roomkit-rs's
  `store::written::record`, `texts`, `private_state` and `room_metadata`.

- `TelegramBot` reads an edit or a delete retried after a try that timed
  out as made when Telegram answers that it is (RMK-2456, HITL 27ccc950),
  as RoomKit's Python provider does: an edit's "Bad Request: message is
  not modified", a delete of one message's "Bad Request: message to delete
  not found". Without a timeout before it, that answer stays the refusal
  it says. A delivery's retry of the change was reported failed though the
  change was made.

- `BotFrameworkTeams` reads a delete tried again after a try that timed out
  as made when the connector answers 404 `ActivityNotFoundInConversation`
  (RMK-2456, HITL 27ccc950), as RoomKit's Python provider does: a `DELETE`
  the connector is asked again after a read that timed out, and the first
  activity of a delivery's retry whose delete timed out. Without a timeout
  before it, that answer stays a refusal. An update tried again is taken
  again: Teams lists no answer to an update already made.

- Gradium STT uses three consecutive semantic inactivity predictions above 0.5
  by default so a transcribed turn can finish even with background noise.
- The SQLite and PostgreSQL stores say their record of a delivery's results
  writes the map alone (`records_delivery_results_alone`), as RoomKit's
  Python stores do (RMK-2456): the kit then records the platform's ids a
  delivery keeps before the delivery leaves its place in the room, as on
  the in-memory store, rather than after it under the room lock.

- The SQLite and Postgres stores refuse an event holding the character
  U+0000 in one of its texts, a key of one of its maps included, and
  delivery results holding one, as RoomKit's Python stores refuse it
  (RMK-2543): `StoreError::Value` naming the event's member, never the
  value (`an event's metadata holds the character U+0000, which a store
  cannot keep`), nothing written. The SQLite store kept it; the Postgres
  store failed in its driver's words. Each write of an event refuses it
  through roomkit-rs's `store::written::event`, and
  `record_delivery_results` through `store::written::delivery_results`.
  The Postgres store refuses an event's chain depth past its column's 32
  bits as Python refuses it, `StoreError::Value` naming the column (`an
  event's chain_depth holds a value the database refuses (22000)`), where
  it failed as unavailable (`a chain depth is out of range`).

- The SQLite store refuses an index, a cursor, a limit or an offset past
  SQLite's 64-bit integer as RoomKit's Python store does (RMK-2578), with
  `StoreError::Value` naming the record or its column, never the value:
  "an event's index holds a value the database refuses (OverflowError)"
  for an event's row (`add_event`, `update_event`, a change's target,
  `write_change_target`); "an event holds …" for the room's next index
  past SQLite's last integer, a page of events and `search_events`; "a
  room holds …" for `advance_delivered_index`, `list_rooms`, `find_rooms`
  and `find_room_ids_by_channel`. It failed as unavailable ("an index is
  out of range"), answered `false`, stored an event at the last index with
  no next one, read a bound as its largest or dropped a cursor. Nothing is
  written. A limit, an offset or a cursor past `i64::MAX` (`u64::MAX`
  meant as "every row", for one) is now refused by both SQL stores, as
  Python's are: read every row with `i64::MAX.unsigned_abs()`, as the
  examples' `every_row()` and roomkit-rs's store contract now do.

- The SQLite store's `find_rooms` with a metadata filter, which pages the
  rooms itself, reads its limit and offset as the lookup without one
  reads them in SQL, as RoomKit's Python store does (RMK-2581): one past
  SQLite's 64-bit integer is refused in the same words, "a room holds a
  value the database refuses (OverflowError)", where it answered a page.

- `PostgresKnowledgeSource`'s search refuses a limit past the 64 bits of
  `LIMIT` as RoomKit's Python source does (RMK-2585): `StoreError::Value`,
  "a document holds a value the database refuses (22000)", the limit
  nowhere, where it read the limit as the largest.

- The Postgres store refuses a delivery index or a cursor past its
  `INTEGER` column, and a limit or an offset past the 64 bits of `LIMIT`
  and `OFFSET`, as RoomKit's Python store does (RMK-2578), with
  `StoreError::Value`: "a room holds a value the database refuses
  (22000)" for `advance_delivered_index`, `list_rooms`, `find_rooms` and
  `find_room_ids_by_channel`, "an event holds …" for a page of events. It
  answered `false`, read a cursor as the column's largest or dropped it,
  and read a bound as its largest.

- The Postgres store refuses an operation given a value the database
  refuses (a NUL in a text or in a JSON member, SQLSTATE class 22) with
  `StoreError::Value`, naming the record and the SQLSTATE in RoomKit's
  Python words: "an event holds a value the database refuses (22P05)"
  (RMK-2565). It failed with `StoreError::Unavailable` carrying the
  server's error, whose context quotes the JSON it read up to the NUL.
  This covers every write, delete and read that sends a caller's value;
  nothing of the driver's error is kept, as a cause or in a span.

- The Postgres knowledge source refuses a document holding a value the
  database refuses (a NUL in its content or in a metadata text) with
  `StoreError::Value`, in RoomKit's Python words: "a document holds a
  value the database refuses (22P05)" (RMK-2568). Its `index` failed with
  the driver's "db error", the server's error kept as its cause, whose
  context quotes the JSON it read up to the NUL. Nothing is written. Its
  `search` refuses a NUL in the query or the room the same way, "a
  document holds a value the database refuses (22021)", where it failed
  with `StoreError::Unavailable`, which a caller may retry.

- The SQLite store refuses a rewrite onto an index or an idempotency key
  another event of its room holds with `EventIndexTaken` or
  `IdempotencyKeyTaken`, as an insert is refused and as RoomKit's Python
  stores refuse it (RMK-2555): `update_event`, the target a change's commit
  writes and `write_change_target` failed with the database's unique
  violation (`StoreError::Unavailable`), as did a change whose own key is
  the one its commit gives its target. Nothing is written, as before. A
  rewrite that gives its event another key now frees the old one in the
  key table Python's store reads (RMK-2551), which kept it, so that a
  Python process reading the file took a new message under it for a
  repeat. roomkit-rs is pinned at 6fa4356bf, whose store contract checks
  these rewrites.

- The Postgres store refuses an event for its idempotency key before its
  index, as RoomKit's Python stores do (RMK-2557, RMK-2560): a rewrite
  (`update_event`, a change's target, `write_change_target`) or an
  `add_event` at an index and under a key both held by other events of
  the room failed with `EventIndexTaken`, the first unique index Postgres
  checks. It now fails with `IdempotencyKeyTaken`, the key read under the
  room's hold, nothing written. A second add of a stored event stays the
  driver's refusal of its id, under another event's key too.

- The SQLite store reads a change's key and a second write of a stored
  event as RoomKit's Python stores do (RMK-2557, RMK-2560): a change under
  the key its target gives up in the same commit takes it, where it failed
  with `IdempotencyKeyTaken`, and a change whose target is gone or
  rewritten onto what another event holds is refused for its target
  first. A second commit or add of a stored event under a key, its own or
  another event's, failed with `IdempotencyKeyTaken`; it is the database's
  refusal of its id again (`StoreError::Unavailable`), as with no key.

- The Postgres store writes the whole record when it rewrites an event, as
  RoomKit's Python stores do (RMK-2540): `update_event`, and the target a
  change's commit or `write_change_target` writes, kept the stored type,
  index, channel data, addressing, links, chain depth, correlation id,
  instant and the source's direction. They are now written, the room and
  the stored delivery results staying; a channel data the row holds as the
  model reads it is kept with what the model does not read, as the content
  is; an index the rewrite moves the event to is held like any other, the
  room's next event coming past it. `update_event` holds the event's room
  first, as a commit does. A rewrite onto an index or a key another event
  holds in the room is refused as an insert is, `EventIndexTaken` or
  `IdempotencyKeyTaken`, where it was the driver's error.

- The local audio transport keeps the session connected when the queue of speaker notifications fills.

- The Buzz relay source masks urllib's refusal of a network location
  NFKC gives a delimiter, and a host urllib names as no address, in a
  time linear in the words' length, as RoomKit's Python masking does
  (RMK-2526): `netloc '` repeated on a line, or a quote then escaped
  quotes no quote closes, took the square of its length (312 KB of
  `netloc '` about 12 s in a release build). The words said are
  unchanged.
- The Python package's copy of RoomKit's masking of a Buzz failure's
  words follows RoomKit's, which masks a URL's user information and the
  URL pieces urllib names in a refusal in a time linear in the words'
  length (RMK-2525): a long run of a scheme's signs, `netloc '` repeated
  on a line, or a quote then escaped quotes no quote closes, took the
  square of its length (100,000 letters about 10 s, 40 KB of escaped
  quotes 4 s). The masked words are unchanged.
- The Discord bot names a file whose name opens with `SPOILER_` as
  discord.py does (RMK-2516): every `SPOILER_` it opens with taken off
  and one written back, in the message's attachments and its file part.
  `SPOILER_SPOILER_a.png` was sent as given, and is now sent as
  `SPOILER_a.png`.
- A delivery provider's send that got no answer writes what httpx raises,
  as RoomKit's Python providers do (RMK-2469): `All connection attempts
  failed` for a refused connection, `Server disconnected without sending a
  response.` for one closed before the answer, h11's `peer closed
  connection ...` words for a cut body, `ReadError` for a reset and
  `ConnectError` for a TLS greeting reset or closed (exceptions with no
  words, which RoomKit's providers name by their class), where the result
  said `the connection to the provider failed`. Telegram names the
  class, `RemoteProtocolError` included, where it said `ReadError` of every
  lost connection. Buzz names a body cut by a reset `ReadError` and a TLS
  greeting lost `ConnectError`, and says the client's words of a name that
  does not resolve, a certificate refused or a proxy's refusal, where it
  said `All connection attempts failed`. A delivery provider keeps the
  client's words for those three.
- The Discord bot writes a file's name as discord.py's form (aiohttp's,
  `quote_fields=False`) writes it (RMK-2443): a quote escaped as `\"`
  where it was `%22`, a tab sent as is where it was `%09`; a name holding
  any other control character (a DEL, an escape, a line break) is refused
  before any request with aiohttp's `ValueError` words, where the bot sent
  it or percent-encoded it.
- The shared HTTP client's reading of Python's IDNA codec (`idna_encoded`)
  decodes a label already in its ASCII form (`xn--`) and holds it to the
  rules of a label past ASCII, as the codec does (RMK-2448): one that
  decodes to a character the codec refuses (`xn--n3h.ü`, a snowman) or
  does not decode (`xn--zz.ü`) is refused. A proxy so named is refused,
  where one that decodes was dialed as written, and an entry of `NO_PROXY`
  written as a URL so named is ignored, where the provider could not be
  built, as Python's client does; the Rust Buzz provider fails each post
  on such a proxy in httpx's words.
- The Telegram rendering follows telegramify-markdown 1.4.4, the version
  an install of RoomKit's `telegram` extra takes (RMK-2468): a rich
  message closes a spoiler left open at the end of its paragraph, heading
  or table cell; a code block whose language leaves no room for its text
  under the limit is sent whole as a rich message of its own, where the
  text was sent unconverted; and a code block cut under the limit keeps
  its `</code>` closing tag out of the text.
- `SqliteStore` reads a row whose JSON text gives a key twice as its last
  value, in its first place, as RoomKit's Python models read it, with the
  roomkit-rs pin moved to 235ec0be for `roomkit_core::json::read`
  (RMK-2470): `get_event`, `list_events` and every other read of a record
  failed on it. `PostgresStore` read it already: a JSONB object keeps one
  value per key, and a JSONB string holding JSON text is read through a
  JSON value.
- `validate_public_url` and `validate_api_base_url` refuse a port that is
  no number, and an authority holding a character NFKC turns into a
  delimiter, with the URL's piece written `'***'`, as RoomKit's Python
  does since RMK-2391 (RMK-2457): `Port could not be cast to integer value
  as '***'`, `netloc '***' contains invalid characters under NFKC
  normalization`. They repeated it, and a URL without a host has its
  password read as the port.
- The SQLite and Postgres stores write an event's `channel_data` as
  RoomKit's Python `ChannelData`, with the roomkit-rs pin moved to
  ceaf8a4e (RMK-2458, roomkit-rs RMK-2424): `provider`, `external_id`,
  `thread_id` and `extra` always, one not set as `null`, then the other
  keys, where an empty one was written `{}`. They refuse an event whose
  channel data holds a member's key with a value the member does not take,
  nothing written, as roomkit-rs's stores do (RMK-2471).
- The Buzz relay source says a relay URL or a proxy whose credentials read
  as a host in brackets without them, as RoomKit's Python source does
  (RMK-2484): urllib refuses such a host where no address reads in it in
  words that repeat it (`ws://[user:s3cret]` gave `'user:s3cret' does not
  appear to be an IPv4 or IPv6 address`, `ws://user:p@[ss:s3cret]`
  `'ss:s3cret' …`), which its error and its log now write `'***' does not
  appear to be an IPv4 or IPv6 address`. The Python package's copy of
  RoomKit's masking follows RoomKit's, http.client's refusal of a control
  character in such a host among it.
- `validate_api_base_url` writes a host in brackets in which no address
  reads `'***'`, as RoomKit's Python does (RMK-2484): credentials in
  brackets, or a password's tail after an unencoded `@` and `[`
  (`https://[user:s3cret]/` gave `'user:s3cret' does not appear to be an
  IPv4 or IPv6 address`), are refused with `'***' does not appear to be an
  IPv4 or IPv6 address`. The HTTP crate's fixtures are captured from
  RoomKit 6dc71c5eb.
- The Buzz relay source says words that name a port http.client finds no
  number with the port masked, as RoomKit's Python source does
  (RMK-2497): a password read as a proxy's port was said as written
  (`nonnumeric port: 's3cret'`), and is now said `nonnumeric port: '***'`.
  http.client writes the port between bare quotes, whatever it holds, so
  the port runs to the last quote of the words: a quote or a closing
  backslash in it is masked too. The Python package's copy of RoomKit's
  masking follows RoomKit's, which masked such a port only up to a quote
  in it.
- The Buzz relay source masks the piece of a URL a parser repeats in
  refusing it wherever its words stand, in the order of RoomKit's Python
  source (RMK-2508). urllib's `Port could not be cast to integer value as
  '…'` was masked only at the head of the words (`proxy rejected
  connection: Port could not be cast to integer value as 'se'` was said as
  written). Other refusals were said as written anywhere:
  httpx's `Invalid port: '…'`, `Invalid IPv4 address: '…'`, `Invalid
  IPv6 address: '…'`, `Invalid IDNA hostname: '…'` and `Invalid
  non-printable ASCII character in URL…, '…'`, and http.client's `URL
  can't contain control characters. '…'`. Each piece is now said `'***'`.
  The proxy httpx names in `Unknown scheme for proxy URL URL('…')` is said
  without its user information (`URL('ftp://user:s3/cret@proxy:3128')`
  gives `URL('ftp://proxy:3128')`). urllib's `netloc '…' contains invalid
  characters under NFKC normalization` is masked mid-text too, between
  its quotes on one line. It was masked only at the head of the words,
  and there also with no quotes or across a line feed, which RoomKit's
  Python leaves as written.
- The Messenger provider declares a Graph API refusal retryable or final,
  as RoomKit's Python `FacebookMessengerProvider` does (RMK-2488):
  retryable for a code Meta says to wait and retry on (1, 2, 4, 9, 17, 32,
  341, 368, 613, 80001, 80006) or a transient status (408, 409, 429, 5xx),
  final otherwise; it declared none. An answer of success it cannot read
  (no JSON, no JSON object, a `message_id` that is no text) is a final
  `invalid_response`, where `send` failed with an error.
- Deepgram Nova preserves the final words of a voice turn when the server sends
  a transcript with `speech_final=true` and `is_final=false`.
- The Buzz relay source words a proxy or a relay URL it refuses without the
  password of one written with no host (`http://user:s3cr/et`,
  `user:s3cret`, `wss://user:s3cret#f`), which its error and its log
  repeated as written, as RoomKit's Python source words it (RMK-2391):
  what follows a scheme's `://` is written `***` (`http://***`), and a URL
  with no scheme is written `***` whole. So is a password with no host
  whose head, before an unencoded `/`, `?` or `#`, reads as a port, digits
  or nothing (`http://user:12/s3cret`, `http://user:12?s3cret`,
  `http://:12/s3cret`, `wss://user:12/s3cret#f`): it reads as a port then
  a path, a query or a fragment, which an address with a port then a path,
  a query or a fragment cannot be told from, whether a proxy's, a relay's
  or a redirect's, so `http://127.0.0.1:8080/path`, which websockets
  refuses, `ws://127.0.0.1:7777/relay#f` and a redirect to
  `http://127.0.0.1:8080/relay` are written `http://***` or `ws://***`
  too, the refusal's words kept. The `:` of an IPv6 address in brackets
  are no port's: `http://[::1]/x` is kept, `http://[::1]:8080/x` written
  `http://***`.
- The Discord bot fits a media's caption and URL into the 2000 characters
  Discord takes in a message: the caption is cut with `...` to what the URL
  leaves, and left out where it leaves none, where Discord refused the
  message (400, error code 50035). A URL that alone passes 2000 characters
  is a failed result, `media_url_too_long`, before any request, as RoomKit's
  Python `DiscordBotProvider` does (RMK-2392).
- The SendGrid provider sends a media and a composite as one email, as
  RoomKit's Python `SendGridProvider` does (RMK-2415): every part in its
  place, in order; a link written in the bodies, never fetched; a `data:`
  URI's bytes attached, a picture among them shown in the HTML by its
  `cid:`. Each failed with `empty_message`. A rich text's `plain_text`, when
  given, is its line of the plain text, the HTML's alternative, alone and in
  a composite; a rich text without one is sent as HTML alone. A reference or
  a `data:` URI that does not decode is refused with `invalid_media`, a
  template without a body with `empty_message`, both final, where it was
  sent as `None`. A `data:` URI not marked `;base64` is read as
  percent-encoded text (RFC 2397), its bytes attached (RMK-2458).
- The Elastic Email provider sends a media and a composite as one email, as
  RoomKit's Python `ElasticEmailProvider` does (RMK-2415): written as
  SendGrid's, a rich text's `plain_text` its line of `bodyText`, but a
  `data:` picture attached as any other file, shown in no body. A message
  that carries a file sends its form as `multipart/form-data`, each file
  under the field `filefoobarname`, its name the part's file name. A media
  type holding a control character is refused with `invalid_media`, final,
  before any request.
- The Discord provider writes a message's `payload_json` part with the
  media type discord.py's client writes, `text/plain; charset=utf-8`
  (RMK-2426); it wrote none.
- VoiceMeUp splits a text past 1000 characters into parts that join back to
  it, byte for byte, as RoomKit's Python `VoiceMeUpSMSProvider` now does
  (RMK-2405): each part ends after its last line break, else after its last
  ASCII white space, where that leaves it at least 500 characters, else at
  1000 characters. It split with `textwrap`, which turned line breaks into
  spaces and dropped the white space at each cut, and a text of spaces alone
  failed with `No segments to send`.
- The Messenger provider sends a media as a Send API attachment, as
  RoomKit's Python provider now does (RMK-2394): a picture, a video, an
  audio file or a document is linked by its URL, a `data:` URI's bytes are
  uploaded as `filedata`, the caption is the text message after it, and a
  composite is sent part by part, where every media failed with
  `empty_message`. A media Meta cannot be sent is `invalid_media` before
  any request: a reference (RFC §6.4), a `data:` URI that does not decode,
  or a media type holding a control character.
- The Discord bot sends a composite part by part, a message each, in order,
  each part as it is sent alone, where a composite holding a media failed
  with `empty_message` and nothing sent. The result names the first
  message, a reply is the first message's, a part Discord refuses ends the
  send with its failure, and a composite's media that does not decode or
  whose URL passes 2000 characters fails before any request, as RoomKit's
  Python `DiscordBotProvider` does (RMK-2398).
- The Discord bot reads a `data:` URI as every provider reads one, through
  RoomKit's `parse_data_uri`, as RoomKit's Python `DiscordBotProvider`
  does (RMK-2407). Its own decoder uploaded a payload with the signs
  outside base64 skipped, cut at a padding within it, or an empty file;
  each is now `invalid_media` before any request, and a missing padding is
  repaired where it was refused. A URI not marked `;base64` is read as
  percent-encoded text (RFC 2397), as roomkit-rs reads it since RMK-2407
  (RMK-2458).
- The Discord bot names a `data:` URI's file from its media type: without a
  file name, it is `attachment.<subtype>` of the URI's own type, else of
  the media's `mime_type`, else of `image/png`, where a URI that declared
  no type was uploaded as `attachment.bin`, as RoomKit's Python
  `DiscordBotProvider` does (RMK-2419).
- The Buzz relay source refuses a relay URL or a proxy whose brackets hold
  no address as urllib refuses it, in its words, as RoomKit's Python source
  does (RMK-2482): an IPvFuture host other than `v`, hexadecimal digits, a
  dot, then more (`ws://[vx]:7777` gives `IPvFuture address is invalid`),
  an IPv6 address whose zone is empty or holds a `%` (`http://[::1%]/x`
  gives `'::1%' does not appear to be an IPv4 or IPv6 address`), and, where
  brackets stand only in the user information, a host after the last `@`
  that is no IPv6 or IPvFuture address (`ws://[user]:p@relay.example/`). It read them and
  tried the connection, a proxy written with no host whose user opens a
  bracket (`http://[v:s3cret]`) among them; `[1.2.3.4%x]` was refused in
  other words.
- The managed llama.cpp provider sends the per-request reasoning token limit
  to the server. Omitting the limit preserves the server default.
- The SQLite and Postgres stores refuse an event added at an index another
  event holds in its room with `StoreError::EventIndexTaken`, nothing
  written, as RoomKit's Python stores raise `EventIndexTakenError` (RFC
  §8.1); a second add of a stored event stays the database's refusal of
  its id. They pass the core's store contract on roomkit-rs 654b4298.
- Managed llama.cpp and its GPU probe inherit only the environment needed for
  model loading, hardware selection and the local runtime.
- The shared HTTP client reads `NO_PROXY` as httpx2 2.17, which RoomKit's
  Python now uses (RMK-2380): a range (`10.0.0.0/8`, `fd00::/8`) exempts its
  addresses, `[::1]` and `*.example.com` are read, and an entry that does not
  read is ignored instead of refusing the provider. A name past ASCII is held
  to Python's IDNA codec as far as the client holds its rules, and a number to
  Python's `int`: a proxy the codec refuses (`http://bü_cher.example`, a
  full-width letter) or whose port passes 4,300 digits is refused, where it
  was read.
- The Rust Buzz provider reads `NO_PROXY` as httpx2 2.17 does, as every
  provider on the shared HTTP client (RMK-2380). RoomKit's Python Buzz
  provider reads it with httpx 0.29 until buzzkit moves to httpx2 (RMK-2377);
  `guide/python.md` lists the entries the two read apart.
- The Rust Buzz provider writes a proxy's name past ASCII with the shared
  HTTP client's reading of Python's IDNA codec, as httpx writes it in
  RoomKit's Python Buzz provider (RMK-2386): a symbol, an old Hangul jamo or
  a combining mark for symbols (`☃.example`) fails each post in httpx's
  words, where it was posted through.
- The Python package imports RoomKit's names from RoomKit's public packages
  alone, and keeps its own copy of the text a transport sends of an event,
  so a RoomKit release that moves an internal module no longer breaks it
  (RMK-2444).
- The Python package requires RoomKit 0.118.0 or later: on RoomKit 0.117,
  whose `TeamsProvider` declares `process_inbound` abstract, the Teams
  provider could not be built (RMK-2453).
- The Teams crate builds as a plain dependency, without its `replay`
  feature: its connector waits between tries through the client
  (RMK-2473).

### Added

- Local audio offers standalone WebRTC AGC2 via the `webrtc-agc` feature. Compare it with the RoomKit reference controller in `voice_channel` using `VOICE_AGC=webrtc` or `simple`.

- Local Smart Turn v3.2 CPU inference and optional semantic endpoints in the voice channel example.

- The local voice example can delegate concurrent reasoning and Open-Meteo weather requests to a second llama.cpp model while the caller continues speaking. The example accepts a custom llama-server executable for the local conversation model. An Anthropic specialist can also run independently of the headset model. Pairing Anthropic in both roles uses Haiku with thinking off for conversation and Sonnet at medium effort for background work.

- The Sherpa-ONNX denoiser can isolate one microphone speaker with VoxLock. Run `voice_channel --enrol` once to save a microphone reference for `DENOISE=voxlock`, or select an existing WAV with `VOXLOCK_VOICE_SAMPLE`. Set `VOXLOCK_ENROLLMENT=auto` to learn the speaker at the start of each session.

- Local TEN-VAD speech boundaries through the Sherpa-ONNX 2.0.3 provider, including microphone pre-roll and independent state per stream. Select it with `VOICE_VAD=ten` in `voice_channel`.

- The sherpa-onnx STT provider loads local streaming transducers from a model
  definition. The voice example includes French Kroko and multilingual Nemotron
  3.5 and accepts custom model definitions at runtime.

- The Uzu provider embeds Uzu 0.7.9 and exposes `trymirai/Qwen4-35B-A3B-M`
  in the Rust and Python model lists. Local inference now requires an Apple
  Silicon Mac running macOS 27 or later.
- Local DPDFNet2 microphone noise suppression through sherpa-onnx, independently selectable from the voice detector and speech recognizer.

- `TelegramBot` and `BotFrameworkTeams` edit and delete a message they sent
  by the platform's id (RMK-2456), as RoomKit's Python providers do:
  `editMessageText`, `deleteMessage` and `deleteMessages` by a hundred;
  a `PUT` and a `DELETE` of the activity on the connector, tried again as a
  request that may be sent twice. Both say `changes_by_provider_message_id`,
  in Rust and in Python, so a Telegram or a Teams channel on them declares
  edits and deletes. An edit of several messages or to anything but a text,
  or a change naming none, is refused with `unsupported_change`.

- The local voice agent accepts typed turns with `--text`. Set
  `MODEL_ROUTING_CONFIG` to choose llama.cpp, Anthropic or OpenAI for each
  route and customize the rule Jev applies to typed or spoken requests.

- The local voice agent can route complex turns to a second Claude model with
  `ANTHROPIC_COMPLEX_MODEL`, using the same Jev call that decides whether to speak.

- The Jev classifier answers RoomKit’s yes/no, choice and score questions. Set
  `CLASSIFIER=jev` in the local voice agent to let it decide when Claude speaks.

- The local Rust voice agent has an offline `--demo-speaking` mode that shows
  how a room keeps listening across silent turns and sends a direct answer to synthesis.

- Gradium streaming STT and TTS can be selected independently in the local voice channel. Its profile includes semantic turn decisions and flush acknowledgements.

- The Rust Deepgram provider supports conversational turn detection with Flux.
  Select `DEEPGRAM_MODEL=flux-general-multi` in the local voice agent to use it
  with a French microphone.

- The local voice agent sends Claude’s first text delta to ElevenLabs over a WebSocket and plays audio while the model is still generating.

- The local Rust voice agent keeps Deepgram listening during ElevenLabs playback, cancels spoken replies on barge-in, and records the rendered portion in the room.

- ElevenLabs synthesizes complete audio clips and streams speech using Eleven v4 Turbo by default. Its speaker example plays PCM as it arrives and accepts a model override through `ELEVENLABS_MODEL_ID`. Set `model_id` to `eleven_multilingual_v2` for the previous default.

- Deepgram speech recognition transcribes audio in batches or streams through the RoomKit STT interface. A microphone example displays partial and final results.

- The Rust Gemini provider supports Gemini 4 Live voice sessions with audio, transcripts and function calling. Try it in the voice example with `--serve-gemini` or `--local-gemini`.

- Uzu runs local chat models on Apple Silicon. The Rust and Python providers download the selected model on first use, reuse its weights across conversations and stream responses on Metal. Function calls and their results use the RoomKit tool loop. The live catalogue reports reasoning controls, supported efforts and the context window of downloaded models. Uzu also supports constrained JSON responses and per-turn sampling options.

- The GPT-Live headset example can look up a demo order during a call with a local skill and the `get_order_status` tool.

- The local audio transport can subscribe to an application-owned microphone and replay speech captured before a voice session starts. Use the GPT-Live example’s `--local-replay` mode to try it.

- The GPT-Live example can use a local microphone and speaker through the new CPAL voice transport.

- `roomkit_providers_client::proxy_variables`: the proxy variables of an
  environment as Python's `getproxies_environment` reads them, for a
  provider that picks its proxy by rules of its own (RMK-2360).
- `roomkit_providers_client::Client::new_in`: the client `Client::new`
  builds, its proxy variables read of the variables given in place of the
  process's, for a provider that reads them first itself (RMK-2371).
- `roomkit_providers_client::idna_encoded`: a name as Python's IDNA codec
  writes it in ASCII, or none where the codec refuses it, as far as the
  client holds its rules, for a provider that writes a name past ASCII as
  httpx does (RMK-2386).
- GPT-Live can delegate reasoning to an application backend. Text appends use the
  model’s 450-token limit for both hosted and application reasoning.

- A WebSocket voice transport connects browser microphones to a realtime channel.
  The `gpt_live` Rust example supports hosted OpenAI calls and offline echo (RMK-2355).

- The OpenAI crate offers full-duplex GPT-Live sessions with a hosted Responses
  backend under the optional `live` feature (RMK-2353).
- The Buzz relay source and provider in Python: `roomkit_providers.buzz.relay`
  (`BuzzRelay`, `Buzz`, `BuzzConfig`, RoomKit's readers), in place of
  RoomKit's `BuzzRelaySource` and `BuzzProvider` (RMK-2360).
- The Buzz provider and relay source, in Rust: `Buzz`, `BuzzRelay` and
  `BuzzConfig` in `roomkit-providers-buzz`, RoomKit's Python `BuzzProvider`
  and `BuzzRelaySource` (RMK-2360), with its readers of an event. The relay
  is reached through the environment's proxy, an `https` one over TLS,
  and redirects, as Python's websockets reaches it; a frame websockets
  cannot read fails the connection with its close, in its words. A proxy
  variable httpx refuses fails each post in httpx's words, the piece of
  the URL they name masked as RoomKit masks it; one it takes is handed to
  the HTTP client as httpx writes it again, a port in its number and a
  name in IDNA (RMK-2371). The source offers no compression, where
  websockets offers `permessage-deflate` (RMK-2373). Held to the cases
  captured on RoomKit's Python provider and source, with buzzkit 0.3.2:
  sends 81 and 3 named, sessions and readings 278 and 4 named, websockets'
  offer of compression set apart from each connection.
- The Discord bot provider and gateway in Python: `roomkit_providers.discord.bot`
  (`DiscordBot`, `DiscordGateway`, `DiscordConfig`, `parse_discord_message`,
  `default_message_parser`), RoomKit's `DiscordBotProvider` and
  `DiscordGatewaySource` over the Rust ones, which take RoomKit's own
  configuration as well (RMK-2347). The gateway is a RoomKit source; a
  host's own parser is handed the package's `DiscordMessage`, where
  RoomKit's hands discord.py's. The recorded cases replay through the
  package: sends 117 and 8 named, dispatches 26.
- The Discord bot provider and gateway, in Rust: `DiscordBot`, `DiscordGateway`
  and `DiscordConfig` in `roomkit-providers-discord`, RoomKit's Python
  `DiscordBotProvider` and `DiscordGatewaySource` (RMK-2347). The gateway
  connects on twilight-gateway and hands on each message, read as
  `parse_discord_message` reads it, and each reaction; the bot implements the
  core's `DiscordProvider` over Discord's REST API, with discord.py's rate
  limits, tries and words of a refusal. Held to the cases captured on
  RoomKit's Python provider: sends 112 and 13 named, dispatches 26. As
  RoomKit's own since 047ddd9fd: a request that got no answer, a channel
  that takes no message and an undecodable `data:` URI are failed sends; a
  `thread_id` that is no Discord id answers no message; a reaction's id
  that is none raises `not a Discord id`; a reaction in a channel that
  takes no message is dropped; the gateway drops the bot's own reactions.
- The generic HTTP webhook provider in Python: `roomkit_providers.http.webhook`
  (`WebhookHTTP`, `HTTPProviderConfig`, `parse_http_webhook`), RoomKit's
  `WebhookHTTPProvider` over the Rust provider, which takes RoomKit's own
  configuration as well (RMK-2326). The body and the headers are built in
  Python, by `build_payload` and `build_headers`, which a subclass overrides
  as it does RoomKit's; the native provider posts them and reads the answer.
  The configuration refuses a URL that names no public destination when it
  is built, in the words of RoomKit's. The recorded cases replay through the
  package as through the Rust provider: sends 67 and 5 named, webhooks 18.
- The generic HTTP webhook provider, in Rust: `WebhookHttp` and
  `HttpProviderConfig` in `roomkit-providers-webhook`, RoomKit's Python
  `WebhookHTTPProvider` on the core's `HttpProvider` (RFC §6.3, RMK-2326).
  It posts RoomKit's envelope as Python's `json.dumps` writes it, signed
  with HMAC-SHA256 in `X-RoomKit-Signature` when a secret is set; a
  `WebhookShape` shapes another body or signs another way, as a Python
  subclass overrides `build_payload` and `build_headers`. Its URL must name
  a public destination, checked when it is built. Any answer of success is
  a delivery, its `message_id` a number as its text; `parse_http_webhook`
  reads a caller's JSON. Held to the cases captured on RoomKit's Python
  provider, replayed as Python or named. `validate_public_url_with` (hidden,
  feature `replay`) takes a resolver in place of the system's, for a
  replay. The client resolves the URL's name again at each send; the
  provider has no `transport` a host pins it with (RMK-1856).
- The Microsoft Teams provider, in Rust and in Python: `BotFrameworkTeams`
  and `TeamsConfig` in `roomkit-providers-teams`, and
  `roomkit_providers.teams.botframework` (`BotFrameworkTeams`, `TeamsConfig`
  and the readers of an activity, the conversation store kept in Python,
  the host's own or RoomKit's in-memory one), RoomKit's Python
  `BotFrameworkTeamsProvider` on the core's `TeamsProvider` (RFC Appendix
  A.6), with its store of conversations (`ConversationReferenceStore`,
  `InMemoryConversationReferenceStore`) and the readers of an activity.
  `verify_signature` gives the verdict of botbuilder's adapter (a
  channel's token names the body's `serviceUrl`), on the keys Microsoft
  publishes, kept a day. `send` posts to the conversation a reference
  keeps, a thread's reply to the thread's first message, as botbuilder
  4.17 posts on msrest and urllib3, its tries again included;
  `create_personal_conversation` and `create_channel_conversation` start
  one; `get_member` and `list_members` read an activity's roster. The
  bot's token is roomkit-auth's `MicrosoftEntra` (a client secret or a
  certificate, as MSAL asks it), its failures in botbuilder's and MSAL's
  words. Held to the cases captured on RoomKit's Python provider,
  replayed as Python or named: activities 83, signatures 64 and 1 (a
  1024-bit key, which ring refuses), configurations 16, conversations
  kept 22, sends 23 and 8 (the fake refuses no connection; a transport's
  words are the port's; MSAL's instance discovery after a refused token
  is not asked), creations 5, rosters 7; and through the Python package,
  calls 57 and 6, signatures 64 and 1, activities 83, configurations 16.
- The Telegram Bot API provider, in Rust and in Python: `TelegramBot`,
  `TelegramBotApi` and `TelegramConfig` in `roomkit-providers-telegram`,
  and `roomkit_providers.telegram.botapi` (`TelegramBot`, `TelegramBotAPI`,
  `TelegramConfig` and the readers of a webhook): RoomKit's Python
  `TelegramBotProvider` on the core's `TelegramProvider` (RFC Appendix
  A.13), the provider of RoomKit's Telegram channel. It renders a text's
  Markdown as telegramify-markdown 1.4.4 does (ported on pulldown-cmark
  0.13.6, its MIT notice kept), splits it under 4096 UTF-16 units, sends a
  long code block as a document, a rich message's buttons as an inline
  keyboard, a media by its link or, for a `data:` URI, its bytes uploaded
  with the message (RMK-2432), a composite part by part, in order
  (RMK-2462), and the Bot API's other methods; it checks a webhook's
  secret token. With `rich_messages`, a text goes first as Bot API 10.1
  Rich Messages, telegramify-markdown's rich path ported too, and is sent
  again with entities only where Telegram refused the first Rich Message
  with an HTTP status, never where it may have gone out (RMK-2463). Held
  to the cases captured on RoomKit's Python provider, replayed as Python or
  named: renders 780 (each also as Rich Messages), 12 texts past a Rich
  Message's limits and 825 splits under smaller budgets, calls 123 and 1,
  secret tokens 9, Updates 35, readers 52.
- The Facebook Messenger provider, in Rust and in Python:
  `FacebookMessenger` and `MessengerConfig` in `roomkit-providers-messenger`,
  and `roomkit_providers.messenger.facebook` (`FacebookMessenger`,
  `MessengerConfig`, `parse_messenger_webhook`): RoomKit's Python
  `FacebookMessengerProvider` on the core's `MessengerProvider` (RFC
  Appendix A.5), the provider of RoomKit's Messenger channel. It sends a
  room's message through the Send API, reads a refusal as Python's reads
  the Graph API's error, checks a webhook's `X-Hub-Signature-256`, and
  reads a webhook's messages as Python's `parse_messenger_webhook` does.
  Held to the cases captured on RoomKit's Python provider, replayed as
  Python or named: sends 82 and 3, signatures 14, webhooks 28.
- The RCS providers of Twilio and Telnyx, in Rust and in Python:
  `TwilioRcs`, `TelnyxRcs` and their configurations, in the Twilio and
  Telnyx crates, and `roomkit_providers.rcs.twilio` and `.telnyx`
  (`TwilioRCS`, `TelnyxRCS`, their configurations, their webhook's
  readers): RoomKit's Python RCS providers on the core's `RcsProvider` (RFC
  Appendix A.7), the provider of RoomKit's RCS channel. Each sends a room's
  message over RCS, falling back to SMS unless the send says not to, which
  Telnyx's `/v2/messages` takes no setting for (RMK-2406), and answers with
  RoomKit's `RCSDeliveryResult`; each cuts a text to what its vendor takes,
  1600 characters (Twilio) or 3072 (Telnyx), with RFC §6.6's `...`
  (RMK-2396); Telnyx's checks a number's capability; each checks a
  webhook's signature as the SMS provider of its vendor does, and reads a
  webhook as Python's `parse_<vendor>_rcs_webhook` does. Held to the
  cases captured on RoomKit's Python providers, replayed as Python or
  named: sends and checks 70 and 7 (Twilio), 88 and 11 (Telnyx);
  signatures 29 and 2, 35 and 5; webhooks 33 and 37, none named.
- The SMS providers of Twilio, Sinch, Telnyx and VoiceMeUp, in Rust and in
  Python: `TwilioSms`, `SinchSms`, `TelnyxSms` and `VoiceMeUpSms` and their
  configurations, one crate each (`roomkit-providers-twilio`, `-sinch`,
  `-telnyx`, `-voicemeup`), and `roomkit_providers.sms.twilio`, `.sinch`,
  `.telnyx` and `.voicemeup` (`TwilioSMS`, `SinchSMS`, `TelnyxSMS`,
  `VoiceMeUpSMS`, their configurations, their webhook's readers) with
  `roomkit_providers.sms.extract_sms_meta`: RoomKit's Python SMS providers
  on the core's `SmsProvider` (RFC Appendix A.1), the provider of RoomKit's
  SMS channel. Each Python method takes what RoomKit's provider of the
  vendor takes; a split MMS's timer runs on the caller's event loop.
  Each sends a room's message, checks a webhook's signature where its vendor
  signs one, and reads a webhook as Python's readers do:
  `parse_twilio_webhook`, `parse_sinch_webhook`, `parse_telnyx_webhook`
  (strict by default), VoiceMeUp's `parse_inbound`, which joins the two
  webhooks of a split MMS (`configure_mms`), and `extract_<vendor>_meta`.
  Each writes the `roomkit.delivery.send_ms` measure where Python's does.
  Twilio and Telnyx cut a text to what their vendor takes of an SMS, by
  the encoding of the text sent, with RFC §6.6's `...` (RMK-2396): Twilio
  1600 GSM-7 septets, or 1600 UTF-16 code units in UCS-2, as its API
  takes them, and 1600 characters to a `whatsapp:` address or of an MMS;
  Telnyx 1530 septets or 670 units, and an MMS's text as the channel cut
  it. A character of GSM-7's extension table takes two septets, and a
  cut to the units' limit that keeps only GSM-7 characters is cut to the
  septets' limit instead. Twilio's API refuses a body past 1600
  characters; a carrier may still refuse a long UCS-2 SMS that the API
  took, which Twilio reports later (30019).
  Twilio checks a JSON body's `bodySHA256`, and Telnyx reads its timestamp
  of ASCII digits and its signature of canonical base64, where Python's
  checks are more lenient (RMK-2284). A webhook's time is held in UTC, a
  time of no zone read as UTC, until the core keeps it as written
  (RMK-2286). Held to the cases captured on RoomKit's Python providers,
  replayed as Python or named: sends 81 and 7 (Twilio), 56 and 6 (Sinch),
  63 and 8 (Telnyx), 82 and 10 (VoiceMeUp); signatures 29 and 2, 16 and 0,
  35 and 5, 2 and 0; webhooks 25 and 9, 25 and 11, 35 and 7, 23 and 23.
  Through the Python binding the same sends and signatures replay so, and
  the webhooks 31 and 3, 28 and 8, 39 and 3, 23 and 23: `extract_sms_meta`
  is the package's, and a `WebhookMeta`'s conversions RoomKit's own.
- SendGrid's and Elastic Email's email providers, in Rust and in Python:
  `SendGrid` and `SendGridConfig` in the `roomkit-providers-sendgrid`
  crate, `ElasticEmail` and `ElasticEmailConfig` in
  `roomkit-providers-elasticemail`, and `roomkit_providers.email.sendgrid`
  and `.elasticemail`, RoomKit's Python `SendGridProvider` and
  `ElasticEmailProvider` on the core's `EmailProvider` (RFC Appendix A.2),
  the provider of RoomKit's email channel. Each writes the
  `roomkit.delivery.send_ms` measure where Python's does. They are held to
  79 cases (SendGrid, 76 replayed as Python and 3 named) and 73 (Elastic
  Email, 63 and 10) captured on RoomKit's Python providers, in Rust and
  through the Python binding. The HTTP crate gains `validate_api_base_url`,
  Python's check of a base URL a key rides to.
- `OpenAI`'s image provider, in Rust: `OpenAiImage` and `OpenAiImageConfig`
  in the `roomkit-providers-openai` crate, RoomKit's Python
  `OpenAIImageProvider` on the contract's `ImageProvider` (RFC §25):
  generations and edits (multipart), whole or as a stream of previews, its
  catalogue Python's. It is held to 53 cases captured on RoomKit's Python
  provider, 52 replayed as Python and one named. A cancelled generation
  tells its attempt unknown; an answer is read to 512 MiB, an event of a
  stream to 64 MiB. The replay harness learns the image surface, and the
  shared client multipart bodies (a random boundary, a control character
  in a header refused), the headers of an answer, larger bounds for a
  provider that asks them, and whether a request that failed in transport
  had left.
- OpenRouter's image provider, in Rust and in Python: `OpenRouterImage` and
  `OpenRouterImageConfig` in the `roomkit-providers-openai` crate, and
  `roomkit_providers.image.openrouter`, RoomKit's Python
  `OpenRouterImageProvider` on OpenRouter's Image API: `n` requests made at
  once, at most ten, each image with its usage and its cost. It is held to
  43 cases captured on RoomKit's Python provider, 41 replayed as Python and
  2 named, in Rust and through the Python binding.
- xAI's image provider, in Rust and in Python: `XaiImage` and
  `XaiImageConfig` in the `roomkit-providers-openai` crate, and
  `roomkit_providers.image.xai` (`XAIImage`, `XAIImageConfig`), RoomKit's
  Python `XAIImageProvider` on xAI's images API: one request for the `n`
  images, a size as an aspect ratio and a resolution tier, an edit as JSON.
  A generation that names a size or a configured resolution sends them,
  where Python's fails before its request: the SDK's `images.generate` takes
  neither. It is held to 62 cases captured on RoomKit's Python provider, 57
  replayed as Python and 5 named, in Rust and through the Python binding.
- Meta's image provider, in Rust and in Python: `MetaImage` and
  `MetaImageConfig` in the `roomkit-providers-openai` crate, and
  `roomkit_providers.image.meta` (`MetaImage`, `MetaImageConfig`), RoomKit's
  Python `MetaImageProvider` on Muse Image: one request for the `n` images,
  the generator's tools off unless asked, the reasoning strength, the
  moderation and the format from the configuration or the call's controls,
  the catalogue's capabilities refusing the rest, an edit as JSON. It is held
  to 68 cases captured on RoomKit's Python provider, 66 replayed as Python
  and 2 named, in Rust and through the Python binding.
- The image providers in Python: `roomkit_providers.image.openai`
  (`OpenAIImage`, `OpenAIImageConfig`) and `roomkit_providers.image.gemini`
  (`GeminiImage`, `GeminiImageConfig`), each a RoomKit `ImageProvider` over
  the Rust provider, in place of RoomKit's `OpenAIImageProvider` and
  `GeminiImageProvider`, taking RoomKit's configuration as well. Each attempt
  crosses to the host's progress callback, which the provider waits for; a
  cancelled generation tells its attempts in flight unknown. The 116 recorded
  image cases replay through them as Python.
- Gemini's image provider, in Rust: `GeminiImage` and `GeminiImageConfig`
  in the `roomkit-providers-gemini` crate, RoomKit's Python
  `GeminiImageProvider` on the contract's `ImageProvider` (RFC §25): an
  interaction of the Interactions API per image, `n` made at once and each
  settled alone, a size asked as a ratio and a tier, an interaction cut at
  the decode limit continued hop after hop as Python's SDK continues it. It
  is held to 63 cases captured on RoomKit's Python provider, every one
  replayed as Python. The replay harness compares the attempts told of
  attempts made at once each in its own order.
- Gemini on Vertex AI, in Rust and in Python: `GeminiVertex` and
  `GeminiVertexConfig` in the `roomkit-providers-gemini` crate, and
  `roomkit_providers.llm.vertex` (`GeminiVertex`, `GeminiVertexConfig`) as a
  RoomKit `AIProvider`, in place of RoomKit's `GeminiVertexProvider`. It is
  held to the cases captured on RoomKit's Python provider, 39 wire cases, 27
  replayed as Python, 12 named (a token that cannot be had fails before the
  request; an external account is not taken; a failed listing), and to the JSON forms of its configuration. It calls as the
  service account of a key file, or as Application Default Credentials
  (the file GOOGLE_APPLICATION_CREDENTIALS names, gcloud's file, the
  metadata server), a borrowed account too, through RoomKit Auth's
  `google-cloud` identities; external accounts are not taken yet.

- PolarGrid, on the chat completions of its edges, in Rust and in Python:
  the `roomkit-providers-polargrid` crate (`PolarGrid`, `PolarGridConfig`,
  `PolarGridRegion`), and `roomkit_providers.llm.polargrid` (`PolarGrid`,
  `PolarGridConfig`) as a RoomKit `AIProvider`, in place of RoomKit's
  `PolarGridAIProvider`. It is held to the cases captured on RoomKit's
  Python provider, 98 wire cases, each replayed as Python, and to the JSON
  forms of its configuration; it takes RoomKit's own configuration. As
  polargrid-sdk does, it asks the autorouter for an edge where no region is
  pinned, keeps the pick for the whole process, and reads an empty key from
  `POLARGRID_API_KEY`. `available_regions` and `connected_region` are on the
  Rust provider only, for now.

- Rust hosts can supply a renewable OAuth bearer token and a Google Cloud quota project for Gemini model discovery and generation.

- Ollama, on its native API, in Rust and in Python: the
  `roomkit-providers-ollama` crate (`Ollama`, `OllamaConfig`, with `Think`,
  `ThinkEffort` and `KeepAlive` for its two members of two kinds), and
  `roomkit_providers.llm.ollama` (`Ollama`, `OllamaConfig`) as a RoomKit
  `AIProvider`, in place of RoomKit's `OllamaAIProvider`. It is held to the
  cases captured on RoomKit's Python provider, 114 wire cases, each replayed
  as Python but one (a failed listing fails as a failed generation does),
  to the JSON forms of its configuration and to what the ollama SDK makes
  of 40 image texts; it takes RoomKit's own configuration. As Python's, it
  reads an image a path names from the disk, and sends the key
  `OLLAMA_API_KEY` holds where the configuration states no authorization.
- Mistral, on its chat completions, in Rust and in Python: the
  `roomkit-providers-mistral` crate (`Mistral`, `MistralConfig`), and
  `roomkit_providers.llm.mistral` (`Mistral`, `MistralConfig`) as a RoomKit
  `AIProvider`, in place of RoomKit's `MistralAIProvider`. It is held to the
  cases captured on RoomKit's Python provider, 115 wire cases, each replayed
  as Python but two (a failed listing fails as a failed generation does; an
  empty key goes in its header as written, which Python's HTTP client
  refuses), and to the JSON forms of its configuration; it takes RoomKit's
  own configuration.
- Gemini, on Google's Developer API, in Rust and in Python: the
  `roomkit-providers-gemini` crate (`Gemini`, `GeminiConfig`), and
  `roomkit_providers.llm.gemini` (`Gemini`, `GeminiConfig`) as a RoomKit
  `AIProvider`, in place of RoomKit's `GeminiAIProvider`. It is held to the
  cases captured on RoomKit's Python provider, 122 wire cases, each replayed
  as Python but one (a failed listing fails as a failed generation does),
  and to the JSON forms of its configuration; it takes RoomKit's own
  configuration.
- OpenRouter, LiteLLM, Azure and vLLM, in Rust and in Python: `OpenRouter`,
  `LiteLlm`, `AzureAi` and `Vllm` with their configurations in the OpenAI
  crate, and `roomkit_providers.llm.openrouter` (`OpenRouter`,
  `OpenRouterConfig`), `.litellm` (`LiteLLM`, `LiteLLMConfig`), `.azure`
  (`AzureAI`, `AzureAIConfig`) and `.vllm` (`VLLM`, `VLLMConfig`, in place
  of RoomKit's `create_vllm_provider`) as RoomKit `AIProvider`s. Each is
  held to the cases captured on RoomKit's Python provider of the vendor,
  220 wire cases, every one replayed as Python, and to the JSON forms of its
  configuration. LiteLLM's listing dates the proxy's prices in UTC; an
  Azure call with an empty key is refused before any request.
- xAI, Cerebras, Qwen and Meta, in Rust and in Python: `Xai`, `Cerebras`,
  `Qwen` and `Meta` with their configurations in the OpenAI crate, and
  `roomkit_providers.llm.xai` (`XAI`, `XAIConfig`), `.cerebras`
  (`Cerebras`, `CerebrasConfig`), `.qwen` (`Qwen`, `QwenConfig`) and
  `.meta` (`Meta`, `MetaConfig`) as RoomKit `AIProvider`s. Each is held to
  the cases captured on RoomKit's Python provider of the vendor, 202 wire
  cases, every one replayed as Python, and to the JSON forms of its
  configuration; each takes RoomKit's own configuration of the vendor, and
  names itself as RoomKit's provider does.
- DeepSeek, Kimi and MiniMax in Python: `roomkit_providers.llm.deepseek`
  (`DeepSeek`, `DeepSeekConfig`), `roomkit_providers.llm.kimi` (`Kimi`,
  `KimiConfig`) and `roomkit_providers.llm.minimax` (`MiniMax`,
  `MiniMaxConfig`), the Rust providers of the OpenAI crate as RoomKit
  `AIProvider`s. Each takes RoomKit's own configuration of the vendor, and
  names itself as RoomKit's provider does. The three Rust providers are held
  to cases captured on RoomKit's Python providers, as OpenAI's is: 145 wire
  cases, every one replayed as Python, and the JSON forms of their
  configurations, which they now read and write.
- A managed llama.cpp provider for Rust and Python. Load a local GGUF or a
  Hugging Face reference, stream tool calls and release the local model on close.

- `roomkit-providers-sqlite`: RoomKit's conversation store in one SQLite
  file, for a host built on RoomKit's Rust core. `SqliteStore` and its
  options are the crate `roomkit-sqlite` of RoomKit's Rust workspace,
  moved as it was: the file of RoomKit's Python `SQLiteStore`, which
  either implementation reads. The store passes the core's store
  contract (`roomkit::testing::check_conversation_store`). The server
  examples run on it. It needs Rust 1.92, as in RoomKit's core. Rust
  only: RoomKit's Python keeps its own.
- `roomkit-providers-postgres`: RoomKit's conversation store, room lock
  and knowledge source on Postgres, for a host built on RoomKit's Rust
  core. `PostgresStore`, `PostgresAdvisoryLockManager`,
  `PostgresKnowledgeSource` and their options are the crate
  `roomkit-postgres` of RoomKit's Rust workspace, moved as it was: the
  schema of RoomKit's Python `PostgresStore`, byte for byte, the same
  advisory keys, a store both implementations share. The store passes
  the core's store contract (`roomkit::testing::check_conversation_store`).
  An application that takes it repeats the root patch of the Postgres
  driver its README names. It needs Rust 1.92, as in RoomKit's core.
  Rust only: RoomKit's Python keeps its own.
- `roomkit-providers-opentelemetry`: RoomKit's telemetry on OpenTelemetry,
  for a host built on RoomKit's Rust core. `OpenTelemetryProvider` and
  `OpenTelemetryProviderOptions` are the provider that was the core's
  feature `opentelemetry`, with the options and the behaviour it had there:
  the kit's spans and metrics handed to an OpenTelemetry SDK tracer and
  meter provider, a turn of another process in its owner's trace. It starts
  its spans under the current span's context, which the core gives by its
  public `telemetry::get_current_telemetry_ctx`. It needs Rust 1.92, as
  in RoomKit's core. Rust only: RoomKit's
  Python keeps its own.
- `roomkit-providers-redis`: RoomKit's turn backend across processes, on
  Redis, for a host built on RoomKit's Rust core. `RedisTurnBackend` is the
  backend that was in the core, with the constructor and the operations it
  had there; `RedisTurnBroker` and `RedisTurnRegistry` are its two services,
  the ports of the core's `DistributedTurnBackend`, which
  `RedisTurnBackend::broker` and `RedisTurnBackend::registry` give. The
  keys, the scripts and the messages are those of RoomKit's Python backend:
  a Rust process and a Python process on one server serve each other's
  turns. Rust only: RoomKit's Python keeps its own.
- A generation's time to first token is recorded for a host built on
  RoomKit's Rust core, as the metric `roomkit.llm.ttfb_ms`, under the
  provider's name and its model: once, at the first text or reasoning of a
  stream, never at a call's fragment, and as a whole Chat Completions
  answer arrives. The providers that left RoomKit's Rust core recorded it;
  these did not. In Python, the provider classes already recorded it.
- How an answer ended is told in the vocabulary of RoomKit's provider
  contract, `FinishReason`, in Rust and in Python: each provider maps its
  vendor's words (Anthropic's `end_turn` is `stop`, `tool_use` is
  `tool_calls`, `max_tokens` is `length`), and a word it does not know is
  no reason. `AiResponse::finish_reason` and `StreamDone::finish_reason`
  are `Option<FinishReason>`, where they were text.
- The providers are built on RoomKit's Rust core: what a provider is, the
  request it is asked (`AiContext`), the answer and the events it gives and
  its failure are `roomkit-ai`'s, at the revision the workspace names. This
  repository defines no contract of its own.
- `roomkit-providers-python-forms` (`bindings/python-forms`): the JSON
  forms of RoomKit's Python models, read into and written from the types of
  RoomKit's Rust core, for what crosses to Python and what a recorded case
  holds.
- Each of these types that is a model in RoomKit's Python implementation
  reads and writes the JSON that model gives with `model_dump(mode="json")`,
  checked against examples written by RoomKit's Python. A number is read to
  the float Python wrote, a number of 16 or 17 digits included. As in
  Python, a request's JSON form never carries the credential of one request:
  it is written masked.
- A model is read from a JSON object only, and a name or a `type` from a
  JSON string only, as Python reads them. A refusal that names a value quotes
  it as Python's `repr` does. The crate's documentation lists where input is
  stricter than Python's and what the JSON parser reads differently.
- `roomkit-providers-http`: `validate_public_url`, which checks that a URL
  names a public destination before a transport is given it. It refuses a
  host that is this machine by name, an address that is loopback, private,
  reserved or multicast, or otherwise off the public internet, in the forms
  the URL parser of `reqwest` reads, and a name one of whose addresses is,
  as it resolves when the call is made. It decides as `validate_public_url`
  of RoomKit's Python implementation, in the same words, on a table of 406
  URLs and addresses. Its README lists
  where it differs and what it does not guard: a name the client resolves
  again, a client behind a proxy, redirects, and a name when resolution is
  turned off.
- `rust-examples`: fourteen RoomKit agents on these providers, each a
  program that checks what it shows against a local fake of its provider's
  wire (`make examples` runs them): a first agent on `OpenAi` and on
  `Anthropic`, a response schema, a fallback model, a streamed answer,
  tools, skills, MCP tools, and an agent served over WebSocket. They are the
  examples RoomKit's Rust core ran on its own providers, moved here with
  what they share, since the core holds no provider any more. Five of them
  ask a real model instead when `OPENAI_BASE_URL`, `OPENAI_API_KEY` and
  `OPENAI_MODEL` are set.
- `roomkit-providers-openai`: `DeepSeek`, `Kimi` and `MiniMax`, the
  providers of three vendors that speak Chat Completions with rules of their
  own, with `DeepSeekConfig`, `KimiConfig` and `MiniMaxConfig`: where a
  round's earlier reasoning goes back, how a reasoning setting is sent, the
  tool names the vendor's own endpoint takes, whether a response schema is
  taken, and DeepSeek's cache hits in the usage. They are the providers of
  RoomKit's Rust core for these vendors, on this crate's client; the wire
  cases do not cover them yet.
- `roomkit-providers-openai`: a conversation is rendered as Chat
  Completions messages by the renderer of RoomKit's Rust core
  (`roomkit_ai::chat_messages`), in place of the crate's own.
- `roomkit-providers-openai`: `OpenAiConfig`, what a provider for OpenAI's
  Chat Completions is configured with: the names, the defaults and the JSON
  form of `OpenAIConfig` in RoomKit's Python implementation, the key written
  masked. Its `Debug` form prints neither the key nor what a base URL holds
  beside its scheme, host and port, as the HTTP client reads them. The
  crate's README lists where it differs from Python's.
- `roomkit-providers-openai`: `OpenAi`, a provider for OpenAI's
  Chat Completions and the servers that speak it behind a base URL. It
  answers a request whole (`generate`), as `OpenAIAIProvider` of RoomKit's
  Python implementation does on the cases captured from it; its README lists
  where it differs and why. A redirect is refused, the key appears in no
  failure, an answer past 4 MiB fails, a 200 whose body is JSON and no
  completion fails, carrying what the body says of it, and no key, base URL
  or organization is read from the environment. A request takes again an
  idle connection for 5 seconds, one left idle is closed between 5 and 10
  seconds after its last request, and 100 are kept for a host at most. Every
  request carries `User-Agent: roomkit-providers/<version>`, which a
  `User-Agent` among `default_headers` replaces.
- `roomkit-providers-openai`: a provider goes through the proxies its
  environment names, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
  `NO_PROXY`, read once, when it is built, as RoomKit's Python client reads
  them on a table of 155 environments. A proxy's user and password are read
  as that client reads them and given to the proxy apart from its address,
  so that no character of theirs changes the host a request is sent to, and
  they appear in no failure. A SOCKS proxy is refused, as is a proxy whose
  name holds another sign than a letter, a digit, a hyphen, a dot or an
  underscore, or one at a link-local IPv6 address with a zone; the system's
  proxy settings are not read.
- `roomkit-providers-openai`: a server's certificate is checked against the
  authorities `SSL_CERT_FILE` or `SSL_CERT_DIR` name, else against the
  system's, as RoomKit's Python client checks it; a system that keeps no
  authority is given the public roots compiled in, and one whose store is
  there and does not read builds no provider (`the system's certificate
  store at <path> cannot be read`). A certificate that is refused fails as
  `the provider's certificate is not trusted`.
- `roomkit-providers-openai`: the provider's streams,
  `generate_structured_stream` and `generate_stream`. A stream is pulled,
  and dropping it stops the request and closes its connection. It fails at
  a line or an event past 1 MiB and past 256 MiB in all, and one that stalls
  ends at the configuration's timeout. A stream that ends with neither a
  finish reason nor its end mark fails after what came, and hands no whole
  call; one whose body ends inside an event is read as one that ended
  before that event; a finish reason that is an empty text says nothing, and is no stop;
  a JSON error object in place of a stream fails as the status it names; a
  byte order mark that starts a stream is ignored.
- `roomkit-providers-openai`: `list_models`, the models the endpoint lists,
  each filled from the crate's catalogue where it knows the model.
- `roomkit-providers-openai`: a request the server refuses fails as
  `the provider answered HTTP <status> (<type>, <code>): <message>`, from
  the body's error object alone, or from what a server words its refusal
  with under `detail`: a text, or a list, of which each entry's `msg` and
  the place its `loc` names are said. A body that is no JSON is not echoed. The
  failure says the context overflowed when the body says so, by its code or
  by its words.
- `roomkit-providers-openai`: no failure's text repeats a secret of the
  configuration a server sends back (the key, a default header's value, a
  base URL's user information), nor the key a host lends one request, as it
  is, as a URL writes it or as the failure's own code writes it again, nor a
  control character or a character that shows nothing; a secret shorter than
  8 characters is not searched for. The README says what a failure repeats
  of an answer, and the bounds of a stream's calls.
- `roomkit-providers-openai`: a base URL with user information is sent with
  it as Basic credentials, in place of the key, as Python's client does. A
  base URL for which the client and Python's would not send the same
  request, and a timeout the clock cannot count, are refused when the
  provider is built.
- `roomkit-providers-openai`: `supports_vision` answers as Python's
  provider; the configuration's `vision` states it where the provider would
  not.
- `roomkit-providers-openai`: the Responses API, chosen with
  `OpenAiConfig::api` (`OpenAiApi::Responses`): stateless requests, an
  answer's reasoning items sent back inside one tool loop, and the tools
  under a namespace with `tool_namespace`.
- `roomkit-providers-openai`: `OpenAiConfig::token_source`, a host's source
  of renewable bearer tokens (`TokenSource`), asked before each try of a
  request, in place of the key.
- `roomkit-providers-openai`: two examples, which `make all` runs:
  `local_server` asks a stand-in server on a local port once whole and once
  streamed, and `behind_a_proxy` asks through a stand-in proxy named by the
  environment alone.
- `roomkit-providers-client`: the HTTP client a provider is built on, which
  `roomkit-providers-openai` is now written on: a request and its tries, the
  proxies and the certificate authorities read from the environment, the
  bounds of an answer and of a stream, the base URLs refused when a provider
  is built, the one exit of failures and, for a provider's tests, the replay
  of its recorded wire cases and a fake of an endpoint or of a proxy, over
  plain HTTP or over TLS. A provider crate holds its wire and nothing else.
  The failure of a generation leaves with its request, so that the key a
  host lends one request is in no failure of any provider, and the replay
  asks each generation again with a lent key that a refusal repeats. A
  provider gets the exit of its failures from its client (`Client::exit`),
  which adds the credentials of the proxies it read, and makes a header of
  its configuration with `configured_header`, whose value no `Debug` form
  shows; the `Debug` form of a `Call` shows the origin of its URL, the
  names of its headers and the size of its body. `Timeouts::new` is the
  only way to make timeouts. A provider a test points at a fake, and one a
  replay drives, go through no proxy of the environment. `catalogue` reads
  a model catalogue and the page of a listing, once for every provider.
- `roomkit-providers-anthropic`: `AnthropicConfig`, what a provider for
  Anthropic's Messages API is configured with: the names, the defaults and
  the JSON form of `AnthropicConfig` in RoomKit's Python implementation, the
  key written masked. Its `Debug` form prints neither the key, nor an extra
  header's value, nor what a base URL holds beside its scheme, host and
  port. The crate's README lists where it differs from Python's.
- `roomkit-providers-anthropic`: `Anthropic`, a provider for Anthropic's
  Messages API and the servers that speak it behind a base URL: whole
  answers (`generate`), streams (`generate_structured_stream`,
  `generate_stream`) and the model listing (`list_models`). It does as
  `AnthropicAIProvider` of RoomKit's Python implementation on 315 of the 383
  cases captured from it; its README says why it differs on the 68 others,
  reason by reason. It is written on `roomkit-providers-client`, as the OpenAI
  provider is, with the same guarantees: a redirect is refused, no secret
  appears in a failure, every size a server controls is bounded, a stream
  that ends with neither a stop reason nor the event that ends its message
  fails after what came, a JSON error object in place of a stream fails as
  the status its type names, and no key, base URL or header is read from
  the environment. The key of one request goes in that request's header
  alone. `make all` runs its example, `local_messages`, against a stand-in
  server on a local port.
- `roomkit-providers-anthropic`: a request the server refuses fails with the
  message of the API's error object as its whole text
  (`messages.2.content.1: Invalid signature in thinking block`), its status
  in `status_code`; a body that states no message is not echoed, and the
  text is then the status and its reason.
- A request that got no answer in time fails as `Request timed out.`, the
  words of RoomKit's Python implementation.
- `roomkit-providers`, the Python package (CPython 3.12 or newer, Linux
  x86_64, built from the repository), for RoomKit, which it depends on
  (0.117): `roomkit_providers.llm.openai` holds `OpenAI` and `OpenAIConfig`,
  the Rust OpenAI provider behind a native extension. `OpenAI` is a RoomKit
  `AIProvider`, to give an `AIChannel` in place of RoomKit's own: it takes
  an `AIContext`, gives RoomKit's models, and raises RoomKit's
  `ProviderError` and `ResponseSchemaError`. A context's metadata does
  not cross to the provider, and the credential of one request crosses
  apart, and is in no failure of that request. A context the contract
  refuses, or one with no JSON form, fails before it is sent, with RoomKit's
  `ProviderError` under the provider's label; so does a defect of the native
  code, wherever it shows, and a stream that closes without its end. A
  refused configuration leaves no secret in a traceback's frames, and a
  configuration's refusal never shows the value refused. The calls run on
  four threads of the package's own, whatever their number. A child forked
  after its parent's first call is refused in Python, before it enters the
  native code. Cancelling a call's task, or closing a stream, closes its
  connection. There is no `transport` parameter. The guide
  (`guide/python.md`) says how to switch and what differs.
- `roomkit-providers`: the time to the first token is recorded under
  RoomKit's name, `roomkit.llm.ttfb_ms`, by one rule for every provider: a
  stream at its first text or reasoning that is not empty, a whole answer
  when it came, if it holds text or reasoning. A whole answer of tool calls
  alone records none, where RoomKit's OpenAI provider records one.
- `roomkit-providers`: what a provider's module holds is the members of its
  configuration and one class statement. How a provider is built, what
  guards it, and every entry into the native module are written once for
  every provider.
- `roomkit-providers`: `roomkit_providers.llm.anthropic` holds `Anthropic`
  and `AnthropicConfig`, the Rust Anthropic provider as a RoomKit
  `AIProvider`, to give an `AIChannel` in place of RoomKit's own. It takes
  RoomKit's `AnthropicConfig` too, sends the key a context lends one
  request in that request alone, and replays through the package the cases
  recorded on RoomKit's Python provider. It was added with no change to what
  every provider shares. The guide says what differs for a host that
  switches.
- `roomkit-providers-http` depends on no HTTP client: it reads a host with
  the `url` crate, the parser `reqwest` reads a URL with.
- `roomkit-providers-http` is licensed `MIT AND Unicode-3.0`: its list of
  the characters that normalize to a delimiter of a URL is derived from
  Unicode data, and the crate ships that data's license, `LICENSE-UNICODE`,
  beside its own.
