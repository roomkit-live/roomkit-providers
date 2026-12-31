# Voice and video examples

Programs to run on your machine, from a call in the browser to a local voice
agent with a camera. Most of them use a paid service, a microphone or both.

Clone [roomkit-examples](https://github.com/roomkit-live/roomkit-examples) next to
this repository and run the commands from the root of `roomkit-providers`.

- [Talk in the browser](#talk-in-the-browser)
- [Talk with a headset](#talk-with-a-headset)
- [The voice channel example](#the-voice-channel-example)
- [The local voice agent](#the-local-voice-agent)
- [Preview a webcam](#preview-a-webcam)
- [Ask the voice agent about the webcam](#ask-the-voice-agent-about-the-webcam)
- [Speak one sentence](#speak-one-sentence)
- [Transcribe a microphone](#transcribe-a-microphone)

## Talk in the browser

### Gemini Live

With `GEMINI_API_KEY` set in the server environment, start a Gemini 4 Live call from the repository root.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-gemini
```

Open <http://127.0.0.1:8787/>, click **Start conversation** and allow microphone access. Speak into the microphone to hear Gemini’s response and see both sides of the transcript. The server defaults to `gemini-4-live` and keeps the API key on the server. To try **Gemini Live 1**, run the same command with `GEMINI_LIVE_MODEL=gemini-live-1`. Rust applications can use `GeminiLiveProvider` from the Gemini crate with the `live` feature. [Gemini crate guide](../crates/roomkit-providers-gemini/README.md#gemini-live-voice)

To try [Gemini Live Duplex 1](../crates/roomkit-providers-gemini/README.md#gemini-live-duplex-1), restart the server with the following command.

```sh
GEMINI_LIVE_MODEL=gemini-live-duplex-1 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-gemini
```

Reload the page and use a headset. Try asking a follow-up while the assistant is still speaking. Duplex is optimized for English. Click **Hang up** when you finish. The microphone stays open and [Google counts silence as session time](https://aistudio.google.com/docs/live-api/duplex#websocket-keepalive).

### GPT-Live in the browser

With `OPENAI_API_KEY` set in the server environment, run this command from the repository root.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve
```

Open <http://127.0.0.1:8787/> with a headset, click **Start conversation** and allow microphone access. Ask a question, listen to the response, then ask a follow-up in the same call. **Hang up** releases the microphone and ends the session. The Rust server uses `gpt-live-1.1` with hosted reasoning on `gpt-5.6-terra`. Set `OPENAI_LIVE_MODEL` or `OPENAI_REASONING_MODEL` to select models available to your account. The API key stays on the server.

To try GPT-Live 1.2 audio, set `OPENAI_LIVE_MODEL=gpt-live-1.2` before
starting the server. For direct browser-to-model video, see
[GPT-Live camera input](../crates/roomkit-providers-openai/README.md#direct-gpt-live-camera-input).
See [reply timing and audio delegation](../crates/roomkit-providers-openai/README.md#gpt-live-reply-timing-and-caller-audio).

Select **WebRTC** to send microphone audio and hear replies on a native browser audio track. The [WebRTC provider guide](../crates/roomkit-providers-webrtc/README.md) covers room binding, signaling and TURN. **WebSocket** remains the default.

Use `--serve-mock` to hear a local microphone echo without credentials. Running the example with no arguments checks two audio exchanges and hangup against a local GPT-Live stand-in.

### Fish Audio Realtime

Set `FISH_API_KEY` on the server and run the browser example with `realtime-1-mini`.

```sh
FISH_LANGUAGE=fr-CA cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-fish
```

Open <http://127.0.0.1:8788/>, wear headphones and select **Start conversation**.
Select **Hang up** to end the billable session. The [Fish Audio guide](../crates/roomkit-providers-fish-audio/README.md)
covers voice selection, interruptions and headset examples with RoomKit tools in Rust and Python.

### Muse Realtime Voice

Set `META_API_KEY` in the server environment, then run the following command
and open <http://127.0.0.1:8787/>. Select **Hang up** to stop billing.

```sh
META_REALTIME_VOICE=cedar cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live -- --serve-meta
```

The [Meta guide](../crates/roomkit-providers-meta/README.md#muse-realtime-voice)
covers 24 kHz audio and turn detection. The [Python example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/realtime/providers/meta_realtime.py)
demonstrates both RoomKit and hosted reasoning with an application tool.

## Talk with a headset

Plug in a headset. For Gemini, export `GEMINI_API_KEY` and run the following command. Set `GEMINI_LIVE_VOICE` to choose a voice for the local headset.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local-gemini
```

For GPT-Live, export `OPENAI_API_KEY` in the same shell. On Debian or Ubuntu, the native build requires `libasound2-dev` and `pkg-config`.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example gpt_live --features local-audio -- --local
```

Speak when the call is ready. Ask a follow-up after the first reply. Ctrl-C closes the session and releases both devices. Use `--local-mock` for microphone echo without an account. Use `--local-replay` or `--local-replay-mock` to speak three seconds before the session opens and replay that phrase from a microphone mark. The example opens the system default input and output. To select a device, set `AUDIO_INPUT_DEVICE` or `AUDIO_OUTPUT_DEVICE` to its exact CPAL name or ID. With headphones, the microphone stays open during playback so you can interrupt. Set `MUTE_MIC=1` when using speakers to mute capture while audio plays.

### Look up an order

For a small RoomKit application, start with the [order conversation](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/order_conversation.rs).
It registers a skill and a tool on a realtime voice channel, attaches the channel to a room,
and starts a microphone session. Run it with your headset and `OPENAI_API_KEY` set.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example realtime_voice_local_openai_live
```

Ask “Where is my order?” in your language. When asked for its number, say **1042**.
The terminal prints `get_order_status(1042) -> shipped` and you should hear that status
in your language. Order **0073** is processing. An unknown four-digit number returns
`not_found`. The two orders are local demo data. The full example’s `gpt_live --local-orders` runs the same conversation.

For open-microphone playback on speakers, try the same conversation with acoustic echo cancellation:

```sh
AEC=webrtc MUTE_MIC=0 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webrtc-aec --example realtime_voice_local_openai_live
```

Ask about 1042, then interrupt the answer to ask about 0073. Set `AEC=0`
to compare on the same device. Device timestamps supply the delay unless
`AEC_DELAY_MS` sets a fixed delay of 1–500 milliseconds.

The [order-status skill](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/skills/order-status/SKILL.md) guides the
conversation. The [Rust handler](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/gpt_live/orders.rs) supplies the status.
To run a standalone copy, place the skill at `skills/order-status/SKILL.md` beside the binary.

### Open a call with a wake phrase

To open a call with a spoken phrase, try the [wake word example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/wake_word/main.rs).
A local French recognizer waits for the phrase, and GPT-Live hears nothing before it:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webrtc-aec,sherpa-onnx --example wake_word -- "salut marcel"
```

Say “Salut Marcel, quelle est la capitale du Canada ?” in one breath. The call stays open for
what follows. It ends when you say goodbye or have not spoken for 30 seconds (`QUIET_SECONDS`), and
the recognizer listens again. `OPENAI_LIVE_VOICE` selects the voice and `VOICE_STYLE` describes how
it should sound. Set `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` to ask
for music too. The example's header explains how to create them. The first run downloads the
recognizer (57 MB), whose weights are for [noncommercial use](../crates/roomkit-providers-sherpa-onnx/README.md#wake-phrases).

### Talk about a photo

For a photo conversation on OpenAI Realtime, use a headset and a local PNG or JPEG:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example realtime_voice_openai_image -- ./photo.jpg
```

Set `OPENAI_API_KEY` as for the order example. The model describes the photo,
then you can ask a spoken follow-up in the same session. `IMAGE_PROMPT` changes
the question and `OPENAI_REALTIME_MODEL` selects the model.

## The voice channel example

The [minimal voice channel example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/main.rs) puts a headset and one AI channel in a room. Export `DEEPGRAM_API_KEY` and `ELEVENLABS_API_KEY`, then run:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel
```

The example loads [LiquidAI LFM3-1.7B](https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF) locally through llama.cpp before it opens the microphone. The first run downloads the server and Q4_K_M weights if needed. Set `LLM_MODEL` to a local GGUF path or a Hugging Face reference to use another model. Set `LLM_SERVER_BINARY` to a compatible llama-server executable when the local conversation model needs a newer build. For an existing llama.cpp chat server, set `LLM_BASE_URL` to its API base including `/v1` and `LLM_MODEL` to its served alias. The background model keeps its own runtime configuration. Set `LLM_PROVIDER=anthropic` and export `ANTHROPIC_API_KEY` to use Claude Haiku instead. Set `LLM_PROVIDER=meta` with `META_API_KEY` for Muse Ember. Recognition and synthesis remain independently selectable.

The example calls `voice.say()` to speak a greeting through ElevenLabs. Set `VOICE_GREETING` to choose the words. Then speak normally. The AI channel streams its reply into synthesis.

WebRTC echo cancellation is enabled by default in this build. Speak over a reply to interrupt it. Use `AEC=0` to disable cancellation with headphones. Set `AUDIO_INPUT_DEVICE` or `AUDIO_OUTPUT_DEVICE` to select a device by name. Recognition defaults to French with Deepgram Nova-3. Set `STT_LANGUAGE` to choose another language.

### Choose recognition and synthesis

Select recognition and synthesis independently with `STT_PROVIDER` and `TTS_PROVIDER`.
The voice channel selects the synthesis strategy with `VoiceChannelOptions.tts_mode`.
In the default `TtsMode::Auto`, Phonon, Pocket TTS, Sherpa-ONNX and llama.cpp
use RoomKit's `StreamingTtsAdapter`. The channel runs its filters and hooks
first. Each approved sentence starts one synthesis request. Playback can
begin while the model is still writing. Select `TtsMode::Batch` to send the
complete reply once. A direct `say` call also takes complete text.

Gradium and ElevenLabs keep their native text streams where enabled.
ElevenLabs waits for the whole reply when streaming is disabled or the
model lacks a streaming socket. The local providers retain
`synthesize_stream_input` for callers passing raw token fragments outside a
channel. In a channel use `Auto` or `Adapted` for these providers. `Native`
requires a provider that advertises streaming text input.

To run speech synthesis on another machine with llama-server, select `TTS_PROVIDER=llamacpp`,
set `TTS_BASE_URL` to its API base including `/v1`, and set `TTS_MODEL` to its speech model alias.
For Drama 3, set `TTS_REFERENCE_WAV` to a speaker sample with its matching `.txt` transcript.
Use `STT_PROVIDER=llamacpp`, `STT_BASE_URL` and `STT_MODEL` for a realtime transcription server.
Set `CLASSIFIER=llamacpp` or `CLASSIFIER=mlx` for a local decision model or select another [decision classifier](classifiers.md) for the speaking policy.
See the [llama.cpp provider examples](../crates/roomkit-providers-llamacpp/README.md#speech-from-an-http-server).

### Keep everything local

For an entirely local conversation in French, install the [recognizer and Kokoro](../crates/roomkit-providers-sherpa-onnx/README.md)
or [Pocket TTS](../crates/roomkit-providers-pocket-tts/README.md). Set `LLM_MODEL` to the path of your downloaded GGUF for offline use.

```sh
STT_PROVIDER=sherpa-onnx STT_LANGUAGE=fr TTS_PROVIDER=pocket VOICE_VAD=energy \
  cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx --example voice_channel -- --profile
```

Replace `TTS_PROVIDER=pocket` with `TTS_PROVIDER=sherpa-onnx` to use Kokoro.
Use `TTS_PROVIDER=phonon` for [Phonon](../crates/roomkit-providers-phonon/README.md)
with a cached French 40M model. Set `TTS_VOICE=Noémie` if the voice is cached.
Set `VOICE_OUTPUT_GAIN_DB=-6` to attenuate synthesized speech before it reaches the speaker.
To hear the difference, run `--compare-output-gain new-file.wav` with the local Pocket model installed. The WAV plays one synthesis at its original level and again at −6 dB after a one-second pause.

Run `--sample-local-tts output.wav` to hear the chosen voice say the same French sentence without opening the microphone.

For local Cohere recognition, set `STT_PROVIDER=transcribe-cpp` and point
`STT_MODEL` at a compatible GGUF. See the [build and device settings](../crates/roomkit-providers-transcribe-cpp/README.md#build-and-select-a-device).

For local French recognition, use `STT_PROVIDER=sherpa-onnx` with the
[model selection and native build instructions](../crates/roomkit-providers-sherpa-onnx/README.md#french-speech-recognition).
Use `STT_PROVIDER=gradium` with ElevenLabs, `DEEPGRAM_MODEL=flux-general-multi TTS_PROVIDER=gradium`
with Deepgram Flux, or `STT_PROVIDER=gradium TTS_PROVIDER=gradium` for both.
Export `GRADIUM_API_KEY` when either uses Gradium and `GRADIUM_VOICE_ID` for a specific voice.
The [Gradium provider guide](../crates/roomkit-providers-gradium/README.md) covers turn settings.

### Clean up the microphone

For local microphone noise suppression, build the example with `--features webrtc-aec,sherpa-onnx`,
install the [DPDFNet2 model](../crates/roomkit-providers-sherpa-onnx/README.md), and set `DENOISE=dpdfnet`.
For a second person speaking near the microphone, select `DENOISE=voxlock`
and install the [VoxLock weights](../crates/roomkit-providers-sherpa-onnx/README.md#voxlock-speaker-isolation).
Run `voice_channel --enrol` once and read the displayed passage aloud. The example saves your microphone reference in `~/roomkit-audio/references/voxlock.wav` and reuses it on later runs. You can select a different WAV with `VOXLOCK_VOICE_SAMPLE`. If the reference is missing, the example warns and continues without speaker isolation.
Alternatively, set `VOXLOCK_ENROLLMENT=auto` to learn the voice in each conversation. Speak alone for the first three seconds of detected speech. The saved WAV is used again when you switch back to `saved` (the default).
To keep the nearest voice without recording a reference, build with the `nearfield` feature,
download `nearfield-fast-v2.3.1` and set `DENOISE=nearfield`. See the [Nearfield guide](../crates/roomkit-providers-nearfield/README.md) for its two models and limits.
Every denoiser processes audio before local VAD or provider-driven STT.

Set `VOICE_AGC=simple` to use RoomKit's reference controller, or `VOICE_AGC=webrtc`
to use the local-audio provider's WebRTC AGC2 (build the example with `webrtc-agc`).
Both adjust microphone levels before denoising, VAD and recognition.
With `DEBUG_TAPS_DIR=./debug_audio`, listen to the same passage in `01_raw` and
`03_post_agc` to compare the gain. Live `--diarization` accepts the same capture settings. Add
`DENOISE=dpdfnet` and compare `03_post_agc` with `04_post_denoiser` to hear
the effect of noise reduction on that take. With denoising off, both contain the same samples.

To listen to the same microphone take on both sides of the denoiser, set
`DEBUG_TAPS_DIR=./debug_audio` alongside `DENOISE=dpdfnet`, `DENOISE=voxlock` or `DENOISE=nearfield`. The example prints
a fresh take directory. `headset_01_raw.wav` contains microphone audio after
the transport AEC. `headset_04_post_denoiser.wav` contains the matching audio
sent to VAD or STT, including the model's processing delay. Stop with Ctrl+C
and open either WAV in an audio player. With a local VAD, the same directory contains
files named `headset_05_post_vad_speech_001.wav`, `headset_05_post_vad_speech_002.wav`
and so on, one per completed
speech segment. Each contains the accumulated audio from the detector, including
any padding it kept. A pause can end a segment before the conversational turn ends.

With voice playback enabled, the same take includes `headset_06_outbound_raw.wav`
before postprocessing and `headset_07_outbound_final.wav` after it, both before
transport resampling. To listen without a microphone, set `DEBUG_TAPS_DIR` and run
`voice_channel --compare-output-gain NEW.wav` with the French Pocket TTS model installed.
The comparison plays one synthesis twice with a one-second pause and a 6 dB attenuation.

### Tell the model it was interrupted

The voice example can tell the model where the caller interrupted its previous replies. `VOICE_CUT_NOTE=brief` explains it in the system prompt (the llama.cpp default). `full` uses the standard RoomKit turn note (the hosted model default). `off` omits the explanation and the playback markers from the model’s input. Interruption and playback records still work in every mode. Local voice generation requests thinking off with a zero-token reasoning budget.

### Add a background model

To add a local background reasoning model, set `VOICE_REASONING_MODEL=Qwen/Qwen3-4B-GGUF:Q4_K_M`
or pass the path to a tool-capable GGUF. The example starts a second llama.cpp server on the
first delegation. Both models must fit the machine. LFM3 stays on the headset and can answer
another question while the specialist works. You can also ask for a second city. Each lookup runs
in its own task room and can return before an earlier lookup. With the local voice model, the
specialist receives the exact transcript and up to three recent messages for follow-up questions.
When this specialist is hosted, those messages and the delegated transcript reach its provider. The local voice model keeps the record of earlier tool calls and receives each returning result independently. The specialist uses the configured recognition language for its answer. RoomKit waits for active playback before returning a result to the voice assistant. With
`--profile`, the example logs delegation, the weather lookup and task completion.

Try “What is the weather in Quebec City, Canada?” followed by “While you check, what is two plus
two?” The specialist can fetch current conditions and a two-day forecast. With `VOICE_REASONING_PROVIDER=anthropic`, the specialist instead uses Claude Sonnet with adaptive thinking and medium effort. Set `LLM_PROVIDER=anthropic` as well to put Claude Haiku on the headset with thinking disabled. Export `ANTHROPIC_API_KEY` for either Anthropic role. Set `VOICE_REASONING_PROVIDER=meta` with `META_API_KEY` for a Muse Spark specialist at medium effort. `LLM_MODEL` and `VOICE_REASONING_MODEL` override their respective models. A hosted conversation model receives the transcript and the returned answer. A hosted specialist receives the delegated request and its tool results. Recognition and synthesis can both run locally.

The headset uses the provider selected by
`LLM_PROVIDER` (llama.cpp by default). The weather tool sends the place name and optional country to [Open-Meteo geocoding](https://open-meteo.com/en/docs/geocoding-api)
and its coordinates to the [Open-Meteo Weather API](https://open-meteo.com/en/docs). The public
non-commercial endpoint used by this example needs no API key.

### Filter and trace the speech

The example sets `VoiceChannelOptions::tts_filter` to the shared
[`SpokenMarkdown` filter](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/shared/spoken_markdown.rs). It removes
emphasis markers and divider lines, joins verse lines, and gives paragraphs and
list items a spoken pause. For llama.cpp, the example also removes inline `<think>` blocks and stray closing tags as text streams in. The room keeps the original model text. For French Pocket, select
`TTS_VOICE=estelle` (default) or `TTS_VOICE=fabien`. For Kokoro, select
`TTS_PROVIDER=sherpa-onnx TTS_VOICE=ff_siwis`.

Set `VOICE_TRACE_TEXT=1` with `--profile` to show the microphone transcript accepted for each turn (`STT`) and the streamed reply text passed to synthesis (`LLM -> TTS`). Each speaker stream has its own ID. Text is printed in short lines as synthesis consumes it, including unfinished text when a reply is interrupted.

### Detect turns and interruptions

Set `VOICE_VAD=energy` for energy-based detection or `VOICE_VAD=ten` for neural speech detection after echo cancellation and optional denoising. TEN-VAD uses the same native Sherpa-ONNX build as Kroko. Install its model with `cargo run --release --locked -p roomkit-providers-local-models -- download ten-vad`.
For TEN-VAD, `TEN_VAD_THRESHOLD=0.5` raises the speech probability required for onset from its default of 0.35.
The local detector ends a turn after 500 ms of silence. Each utterance opens its own recognition stream.
In `--profile`, “Local speech start” and “Local speech end” mark the boundaries used by the channel.
With local VAD, build the example with the additional `smart-turn` feature and set `VOICE_TURN_DETECTOR=smart-turn` to judge whether the speaker has finished. The default silence wait after an incomplete decision is 1500 ms. The profile prints each decision, inference time and release after silence. See the [Smart Turn provider](../crates/roomkit-providers-smart-turn/README.md) for model and runtime setup.

Set `VOICE_BACKCHANNEL=phrases` to enable semantic interruption during playback with any recognizer. Ask for a story and say “okay” while it plays. The reply continues and `--profile` prints “Backchannel acknowledged”. Add `VOICE_TRACE_TEXT=1` to see the words that triggered the decision, which can come from a partial transcript. Say “okay, but why?” or “wait” to take the floor. During silence, “okay” starts a normal turn. The phrase detector runs locally and recognizes English and French. This example waits for recognized words before interrupting, including when STT returns only a final transcript. Unset the option or use `off` for the default interruption behavior.

Unset `VOICE_VAD` to use the recognizer's continuous turn detection.

### Measure latency

To profile an interrupted greeting, start a fresh process with `--profile`. Speak over the greeting, then ask the same short question twice more in that session. Each line uses milliseconds on the same monotonic clock. At startup, Deepgram reports its model and endpoint settings.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --profile
```

- `handshake_ms` measures the Deepgram WebSocket opening after the first mic block. Compare its completion timestamp with caller speech; it can overlap the greeting. The connection normally serves multiple turns.
- `last_word_write_to_endpoint_ms` measures from the local WebSocket write containing the recognizer's last word end to receipt of its end-of-turn signal. It includes the silence and network delay. A recognizer that omits word times leaves this field out. The gap between this endpoint and RoomKit accepting the transcript shows any additional local wait.
- `room_to_text_ms` measures from the accepted transcript to the first nonblank model text consumed by the TTS provider. With Anthropic, `request_to_text_ms` ends at Claude's first nonempty text delta. `playback_wait_ms` shows any wait to start the reply stream. `tts_to_pcm_ms` covers the selected TTS connection and synthesis to the first PCM chunk. Greeting PCM is labeled separately.
- With a background model, `request_to_first_token_ms` measures each model request up to its first text or reasoning token. The generation ID connects the metric to the caller or task result. After the first result starts returning, the TTS provider can receive either source. The profile then reports TTS and playback timings by stream and omits microphone-to-speaker timings that it cannot attribute.
- `pcm_to_output_ms` ends at the first device callback observed with newly rendered reply samples. `last_mic_sound_to_output_ms` estimates the perceived pause using the last post-AEC microphone block above −40 dBFS. Noise and residual echo can move that estimate. `room_to_output_ms` starts at the accepted transcript.

### Deliver a reminder

To hear a proactive reminder, run the same example with `--reminder` and ask for a short poem.
When the first reply reaches the speaker, the application calls `kit.deliver()` with
`WaitForIdle`. After playback and a one-second buffer, the assistant tells you your tea is ready
in the language of the conversation. The idle wait is capped at two minutes. The terminal shows the caller’s transcript, the assistant’s response, interruptions and speaker playback. Keep talking after the reminder or press Ctrl+C to quit. The [delivery call](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_channel/reminder.rs)
sets the voice channel as the transport and addresses the assistant.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_channel -- --reminder
```

## The local voice agent

The [local voice agent](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/main.rs) uses Deepgram Nova-3
to transcribe live microphone audio, Claude Haiku 5.5 to answer in a RoomKit room, and
Eleven v4 Turbo to speak it. The microphone and speaker attach to the room through [`VoiceChannel`](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/voice.rs). It groups stable transcript segments at the recognizer’s speech boundary and interrupts playback when the caller speaks. The terminal displays each sentence as the channel
forwards it to ElevenLabs. Short fragments can wait for the next sentence
or the end of the reply. Audio plays
while Claude is still writing, over one WebSocket per reply. The room keeps
the conversation history until you exit.

### Decide when to speak

To try RoomKit's speaking policy offline, run the [three-turn demo](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/speaking_demo.rs).

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features local-audio --example voice_local_agent -- --demo-speaking
```

The demo supplies three final transcripts and scripts the classifier's answers.
The agent listens when asked, keeps the next speaker message in the room, and
answers a direct question using that message as context. The terminal shows
each decision. Only the third turn calls the mock language model and speech
output. This mode runs without API keys, a microphone or a speaker.

### Run it with a microphone

Export `DEEPGRAM_API_KEY`, `ANTHROPIC_API_KEY` and `ELEVENLABS_API_KEY`.
On Debian or Ubuntu the native audio build needs `pkg-config` and `libasound2-dev`. Run from the repository root:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

To let Jev decide when Claude speaks, also export `TYPESAFE_API_KEY` and run:

```sh
CLASSIFIER=jev cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

Try “Claude, just listen for now”, then “The meeting is in the library”,
then “Claude, where is the meeting?” The room keeps the first two turns
as context. Each decision prints its reason and elapsed time.

### Route between models

To route spoken replies between two Claude models, set `ANTHROPIC_COMPLEX_MODEL`.
Routing uses Jev by default. Set [`CLASSIFIER`](classifiers.md) to choose another provider. The classifier judges complexity
in the same request as the speaking decision. The terminal prints the decision
time and, for spoken turns, the selected model.

```sh
ANTHROPIC_COMPLEX_MODEL=claude-sonnet-5-5 cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent
```

Try “Claude, what is the capital of France?” and then “Claude, compare the
trade-offs of taking the train or driving to the meeting.” Simple requests
use `ANTHROPIC_MODEL` (Haiku by default). Complex requests use the second
model. Both see the same room history. A silent turn skips generation and
synthesis. If a speaking turn has no complexity judgment, it uses the
simple model. A failed judgment while the agent is listening keeps it silent.

To choose a provider independently for each route, copy
[`routing.local.json`](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/voice_local_agent/routing.local.json) and set
the GGUF path for your local llama.cpp model. This configuration sends greetings
and factual questions to the local model and requests for advice or explanations
to Sonnet. Both routes accept `llamacpp`, `anthropic` or `openai`.
Configure the [classifier](classifiers.md) and each hosted reply model
(`ANTHROPIC_API_KEY` or `OPENAI_API_KEY`). The classifier receives the conversation for its
decision, including turns answered locally. You can set the optional local
`binary` path to use your own llama.cpp installation. The first local turn starts
`llama-server` and loads the model. Set `"gpu_layers": 0` on a local route to run it on the CPU.

```sh
export MODEL_ROUTING_CONFIG=/path/to/routing.local.json
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec --example voice_local_agent -- --text
```

Type one turn per line and press Ctrl+D to exit. Try “What's the capital of
France?” and “My team keeps missing deadlines. What would you change?”
The terminal prints the selected provider and model before each reply.
Run the same command without `-- --text` to use the microphone and ElevenLabs.
Both inputs use the same room delivery and routing code. Text mode needs only
the classifier and selected models' credentials.

The JSON file takes precedence over `ANTHROPIC_MODEL` and
`ANTHROPIC_COMPLEX_MODEL`. Its optional `instructions` field replaces the classifier's
rule for choosing between `simple` and `complex`. For example, “Use complex
for any support question about billing” lets an application set its own
threshold. The optional `reasoning_effort` applies to both routes. Omit it
to use each model’s default, including for models that do not accept effort.
When `instructions` is omitted, the rule sends requests for advice, explanations,
diagnosis, comparisons and plans to the complex model.

### Turns, echo and timing

When `Listening` appears, speak normally. By default, Nova-3 detects the pause at
the end of your utterance after 600 ms of silence, or a 1.2 s gap after the last
finalized word when background sound masks the silence. The microphone stays open while
Claude answers and ElevenLabs plays. Speak over the reply to stop playback and
use your words as the next turn. With speakers,
WebRTC cancels the rendered audio and the agent checks partial words for
residual echo. With headphones, set `AEC=0` to interrupt on speech onset.
Interrupting also stops the model turn and synthesis. Claude's next turn sees how far the interrupted reply played. Press Ctrl+C to quit.

The built-in Claude configuration requests low reasoning effort. It prints the
selected model, effort and local setup time at startup. At each turn, the
timestamp beside the assistant is the wait from when the conversation loop picks up the
completed transcript (`turn ready`) to the first text sent for synthesis. A turn received during
the previous reply can spend time in the queue before this clock starts.
The timing line also shows the wait from that text to the first ElevenLabs
audio, from that audio to the first observed speaker render, and the total from
turn pickup to that render. A missing milestone reads `n/a`.
Speaker timing uses the native audio callback and counts samples rendered for the current turn. Hardware output latency is outside this measurement.

The `Input` line measures sound in the local PCM fed to recognition, after
echo cancellation when enabled. Each Deepgram endpoint starts a new measurement
window. The first offset measures when sound began relative to the previous
utterance boundary, or to initial listening for the first turn. The next two values show the time from first to last sound and the
quiet audio between the last sound and the endpoint.
The meter checks 10 ms blocks at -40 dBFS RMS. Background noise and residual
echo can cross that threshold, and quiet speech can fall below it.

The `Deepgram` line independently shows how much audio was fed after the last
finalized word when the endpoint arrived. Waiting before speaking is excluded
from this figure. Both lines use input sample time and are shown for endpoints
read directly from recognition. The word gap requires a word timestamp.

### Tune the end of a turn

To compare pause thresholds, run with `DEEPGRAM_ENDPOINTING_MS=300` and
`DEEPGRAM_TRACE_ENDPOINTS=1`. The trace prints the provider signal for each
boundary, including boundaries the room may later discard as echo. Signals received while the assistant is printing a reply appear on stderr after its text ends. Input timing lines stay on stdout and follow the same rule. A `speech_final` result comes from
endpointing. `UtteranceEnd` marks a gap after finalized words. The defaults
are 600 ms for silence and 1200 ms for the word gap. Adjust the latter independently with `DEEPGRAM_UTTERANCE_END_MS`.
Shorter intervals can also split an intentional pause within a sentence.

To use Deepgram Flux for conversational turn detection in French, run the same
agent with `DEEPGRAM_MODEL=flux-general-multi`. Flux decides when the speaker
has finished a thought. Its `EndOfTurn` event starts one Claude reply.
Set `DEEPGRAM_TRACE_ENDPOINTS=1` to see what triggered it (model, timeout or
manual finalization at the end of input). Tune Flux with
`DEEPGRAM_EOT_THRESHOLD` (default 0.7, range 0.5–1.0) and
`DEEPGRAM_EOT_TIMEOUT_MS` (maximum silence, default 5000 ms).
A lower threshold can respond sooner and can cut off a speaker who pauses.

### Change the models or use a recording

Recognition defaults to French. Set `STT_LANGUAGE=en` for English.
`AUDIO_INPUT_RATE` defaults to 16000. Set it to a rate your microphone
supports, such as 48000. Use `DEEPGRAM_MODEL`, `ANTHROPIC_MODEL`,
`ELEVENLABS_MODEL_ID` or `ELEVENLABS_VOICE_ID` to select another model or voice.

Append `-- --pcm question.pcm` to send one recording and hear its reply.
The file must contain little-endian signed 16-bit mono PCM at 16 kHz.
The player adds one second of quiet to the input. When comparing longer
endpoint delays, include enough trailing silence in the recording for a live
boundary to arrive before the stream closes.

## Preview a webcam

Preview frames from a RoomKit video channel with the [local video backend](../crates/roomkit-providers-local-video/README.md).
The example opens camera 0 and displays the processed RGB frames. Press Escape or Ctrl+C to quit.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webcam --example webcam
```

Detect objects locally with [YOLO26n or RF-DETR Nano](../crates/roomkit-providers-object-detection/README.md). The webcam example displays boxes and reports each new category through `OnVideoDetection`.
Add `--track` to number individual objects, including multiple objects of the same category.
To [detect and blur faces](../crates/roomkit-providers-object-detection/README.md#detect-and-blur-faces), use `--detector yunet --model PATH --track --blur-faces`.

## Ask the voice agent about the webcam

Use a chat model that supports tool calls and a separate vision model. This
example uses the local speech models of the [voice channel example](#keep-everything-local). Replace the three paths
with the chat GGUF, the vision GGUF and its matching projector.

```sh
STT_PROVIDER=sherpa-onnx STT_LANGUAGE=fr VOICE_VAD=ten TTS_PROVIDER=pocket \
LLM_PROVIDER=llamacpp LLM_MODEL=/models/assistant.gguf \
VISION_MODEL=/models/vision.gguf VISION_MMPROJ=/models/mmproj.gguf \
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webrtc-aec,sherpa-onnx,local-video --example voice_channel -- --webcam --profile
```

Ask what the camera sees, change the scene, then ask again. The console
reports capture and inference times separately. Set `WEBCAM_DEVICE` to the
camera index (default 0). Press Ctrl+C to end the call.

`--webcam` lets the chat model call `describe_webcam` without further
confirmation. The model is instructed to use it only for explicit visual
questions. Each call uses `camera_capture` from `roomkit-tools-desktop` to
take a fresh photo. Only the local vision model receives the image. The chat
model receives a description or a capture error, even with a hosted chat
service. If another app holds the camera, release it there and ask again
during the same call.

On Linux, install FFmpeg on `PATH`. The tool captures from `/dev/videoN`
and removes its temporary image after reading it. This one-shot capture
does not require the Nokhwa stream used by the standalone `webcam` example.

Omit both vision paths to let llama.cpp load
`Qwen/Qwen3-VL-2B-Instruct-GGUF:Q4_K_M`. The first run may download model
files. Set `VISION_SERVER_BINARY` to select a compatible llama-server build.

### Keep a webcam live during a voice call

For a continuous feed, run the preceding command with `--webcam-stream`
in place of `--webcam`. The local video build needs the native camera
dependencies listed in the [webcam guide](../crates/roomkit-providers-local-video/README.md).
Nokhwa opens the selected camera at startup and keeps it open until Ctrl+C.
If the camera is busy, voice remains available. Release the camera in the
other application and restart the stream.

RoomKit samples the feed every two seconds for the local vision model.
Set `VISION_INTERVAL_MS` to another positive interval in milliseconds.
If the model is still busy, the next sample is skipped. A failed analysis
clears the previous description.

The video channel runs in its own room so ordinary voice turns receive no
automatic scene notes. The assistant is instructed to call `describe_webcam`
only for visual questions. Each call reads the latest published observation
without taking another photo. The chat model, even if hosted, gets that text
and can remember it in the conversation. No video is recorded.

Show a red object, ask a general question, then ask what color the object is.
Replace it with a blue object and ask again after the next analysis.
Use `--profile` to see frame numbers, inference times and tool calls.
Set `VISION_TRACE_TEXT=1` with `--profile` to also print descriptions.
`VOICE_TRACE_TEXT` controls the voice transcript separately.

### Ask how many people are in view

Use `--webcam-people` with the [YOLO26n ONNX file](../crates/roomkit-providers-object-detection/README.md)
and a chat model that can call tools. This mode runs the person detector
locally and needs no vision language model.

```sh
STT_PROVIDER=transcribe-cpp STT_MODEL=/models/transcribe.gguf STT_BACKEND=vulkan \
STT_LANGUAGE=fr VOICE_VAD=ten TTS_PROVIDER=phonon AEC=webrtc \
LLM_PROVIDER=llamacpp LLM_MODEL=/models/assistant.gguf \
VISION_PEOPLE_MODEL=/models/yolo26n.onnx \
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release \
  --features webrtc-aec,sherpa-onnx,transcribe-vulkan,local-video \
  --example voice_channel -- --webcam-people --profile
```

Start alone and ask “How many people can you see?” Have a second person
step into view. The change appears in the profile without starting a voice
turn. Ask “Did anyone just appear?” within ten seconds. The assistant can
call `describe_webcam` for the current count and the last confirmed increase.
The tool sends no pixels, positions or track IDs to the conversation model.

The filter checks at most four frames per second. Two matching observations
establish the initial count or confirm an increase. Three confirm a decrease.
After two seconds without a confirmed observation the count is unavailable.
An increase means more people were detected in the image. The camera cannot
establish identity or prove that someone entered a room.

## Speak one sentence

With `ELEVENLABS_API_KEY` exported and FFmpeg's `ffplay` on the path, speak a sentence on the default output device:

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --example tts_elevenlabs_speaker -- "Hello, this is RoomKit."
```

The example uses Eleven v4 Turbo for low-latency playback. Set `ELEVENLABS_MODEL_ID` to try another model or `ELEVENLABS_VOICE_ID` to select a voice. Use `--stdout` to write raw 16 kHz mono PCM16. [ElevenLabs provider and example](../crates/roomkit-providers-elevenlabs/README.md)

## Transcribe a microphone

Speak into your default microphone to see the partial and final transcripts. Set
`DEEPGRAM_API_KEY` in your environment and choose a language with `STT_LANGUAGE`.

```sh
STT_LANGUAGE=fr cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features microphone --example stt_deepgram_mic
```

Press Ctrl+C to finish the phrase. The [example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/voice/stt_deepgram_mic/main.rs) uses RoomKit’s `SttProvider` interface.
