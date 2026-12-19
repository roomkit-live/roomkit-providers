# `FFmpeg` video stages and room recording for RoomKit

Add this crate to applications that need to decode, scale, encode or record video.
It implements the existing RoomKit video and media recording traits. It uses
the host's `FFmpeg` libraries in process. Only the recorders write files.

## Build

Install pkg-config, Clang and the development packages for libavcodec,
libavformat, libavutil, libswscale and libswresample. On Ubuntu, use the following command.

```sh
sudo apt-get install pkg-config libclang-dev libavcodec-dev libavformat-dev libavutil-dev libswscale-dev libswresample-dev
```

Available codecs depend on the host build. The default encoder uses libx264.
The test suite expects that encoder and all four decoders.

## Inbound video

```rust
use std::sync::Arc;
use roomkit::video::{VideoPipeline, VideoPipelineConfig};
use roomkit_providers_ffmpeg::{FfmpegVideoDecoder, FfmpegVideoResizer};

let config = VideoPipelineConfig {
    decoder: Some(Arc::new(FfmpegVideoDecoder::default())),
    resizer: Some(Arc::new(FfmpegVideoResizer::new(640, 480, true)?)),
    ..Default::default()
};
let pipeline = VideoPipeline::new(config);
# Ok::<(), roomkit::ChannelError>(())
```

Pass the config to a video channel, or call
`pipeline.process_inbound(session_id, frame)` for each complete access unit.
H.264 accepts Annex B or one bare NAL. VP8, VP9 and AV1 take compressed
frames. A transport must assemble fragmented packets before decoding.
Each session and codec waits for its own first keyframe. A decode error
drops the frame and resets that stream. A decoder that needs more input
also returns no frame. Reset a session when its source changes.

The default decoder produces tightly packed RGB24. Select `rgb24`, `bgr24`,
`yuv420p` or `nv12` with `FfmpegVideoDecoder::new`. For 4:2:0 formats use
even dimensions. The resizer preserves the layout, timestamps, sequence
and metadata. Its default bounding box is 640 × 480. It passes through
frames that fit. When scaling, the default keeps the aspect ratio and
rounds dimensions down to even values. Pass `false` for an exact target.
A failed resize logs a warning and preserves the original frame.

## Outbound video

Use one `FfmpegVideoEncoder` per outbound stream. The encoder accepts all
four raw layouts and produces H.264 with chroma subsampling at even dimensions.
An already encoded frame passes through as one buffer. For raw frames,
`VideoEncoderProvider::encode` returns the NAL units of the picture without
start codes. Forward them together with one timestamp. For an Annex B
consumer, prepend a start code to **each** NAL.

`FfmpegVideoEncoderOptions::default()` selects libx264, 30 fps, 2,500,000
bits per second and the veryfast preset. The first raw frame determines
the actual resolution. A resize or reset opens a new stream on the next
frame. Call `flush` to drain delayed output before ending a stream.
`reset` and `close` discard pending output.

## Session recording

Pass a recorder and its configuration to `VideoChannel`. One recorder can
serve several sessions. Each recording has its own encoder and filename.

```rust
use std::sync::Arc;
use roomkit::{VideoChannelOptions, video::{VideoPipelineConfig, VideoRecordingConfig}};
use roomkit_providers_ffmpeg::{FfmpegVideoDecoder, FfmpegVideoRecorder};

let options = VideoChannelOptions {
    pipeline: Some(VideoPipelineConfig {
        decoder: Some(Arc::new(FfmpegVideoDecoder::default())),
        recorder: Some(Arc::new(FfmpegVideoRecorder::new())),
        recording_config: Some(VideoRecordingConfig {
            storage: "./recordings".into(),
            ..Default::default()
        }),
        ..Default::default()
    }),
    ..Default::default()
};
```

The channel taps the processed video before forwarding. Include a decoder for
encoded input. The recorder skips compressed packets and fixes the track size
on the first RGB24, BGR24, YUV420P or NV12 frame. Later frames scale to that
size. An empty recording creates no file. Leaving the session drains delayed
packets and writes the trailer. The file contains video only.

When using the `VideoRecorder` trait directly, call `stop` for the final
path, size, elapsed time and frame count. Rust borrows the handle during
`stop`. The result is authoritative and the handle remains a snapshot.

Defaults are MP4, 15 fps and `auto`. The recorder tries NVIDIA H.264 encoding
and falls back to libx264 if NVENC cannot start. Set `codec` explicitly to
require an encoder, for example `libx264`, `h264_nvenc` or `libx265`. The
host must provide it. Use a positive whole frame rate. As in the Python
recorder, frames use consecutive timestamps at that rate. The result's
`duration_seconds` measures elapsed recording time.

Use a local directory without parent components. Empty storage selects
`./recordings`. The recorder supports `mp4` (also `mp4v`), `mov`, `mkv`
and `avi` with a compatible encoder. By default a session stores the file in
the clear. Set `encryption` to have your cipher process each closed file.
If encryption fails the recorder discards the plaintext. Set
`storage_encrypted_at_rest` only when the storage itself provides encryption.

## Room recording

`FfmpegMediaRecorder` implements RoomKit's `MediaRecorder` (§12.11).
Like Python's `PyAVMediaRecorder`, it writes the room's audio, cameras and
screen shares as separate streams in one file. The default is MP4 with AAC
and H.264. Set `storage_encrypted_at_rest` only for a directory that actually
provides encryption at rest. Alternatively, supply `config.encryption`.

```rust,no_run
use roomkit::{ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    StopRoomRecordingOptions, recorder::{MediaRecordingConfig, RoomRecorderBinding}};
use roomkit_providers_ffmpeg::FfmpegMediaRecorder;
use std::sync::Arc;

# async fn record() -> Result<(), ChannelError> {
let kit = RoomKit::new(RoomKitOptions::default());
let config = MediaRecordingConfig {
    storage: "./encrypted-volume".into(),
    storage_encrypted_at_rest: true,
    ..Default::default()
};
let binding = RoomRecorderBinding::new(Arc::new(FfmpegMediaRecorder::new()), config);
let room = kit.create_room(CreateRoomOptions {
    recorders: vec![binding],
    ..Default::default()
}).await?;
// Attach channels or declare external sources with add_room_recording_track.
let recordings = kit.stop_room_recording(&room.id, StopRoomRecordingOptions::default()).await?;
# kit.close().await?;
# Ok(())
# }
```

Declare all tracks before sending media. The container header fixes the
streams. The recorder warns and skips late declarations. For independent
join times, open one recording per track. An ended track remains in
`result.tracks` if it wrote packets. Empty tracks are omitted.

Use a common clock in milliseconds for all feeds. The recorder buffers
input while waiting for missing camera dimensions. It drops microphone
pre-roll before the last buffered source starts. If a camera never sends
an image, end its feed to release the buffer. Stopping the recording also
writes the available tracks. Gaps over 100 ms in audio are filled with
silence. Without timestamps, progression follows sample and frame counts.

Audio is interleaved mono or stereo PCM at the declared rate, defaulting
to 16 kHz mono. Supported inputs are `pcm_s8`, `pcm_u8`, `pcm_s16le`,
`pcm_s32le` and `pcm_f32le`. Cameras and screens accept the four raw pixel
layouts and the encoded formats listed above. The default video rate is
30 fps. The recorder learns compressed frame dimensions from the bitstream.

Storage is a local directory, defaulting to `./recordings`. Single-file
extensions are MP4, MOV, MKV, AVI, `WebM`, WAV, M4A, Ogg, FLAC and MP3.
Choose codecs compatible with the container and host build. For example,
use `pcm_s16le` for WAV audio. Both stop and shutdown apply the configured
cipher after closing the file. Encryption failure discards the plaintext.

### Record and replay a microphone and webcam

The Rust example joins one participant on a `VoiceChannel` and a
`VideoChannel` before starting either device. RoomKit supplies both tracks
to the room recorder. After capture, the example leaves both sessions,
stops the recording and decodes audio and video from the resulting MP4.
It prints each track's duration. This uses the local device backends and
needs no model, account or network service.

From the repository root, check the same channel and recording path with a
generated tone, a scripted recognizer and dark frames. This mode checks for
visible subtitle pixels after decoding the MP4, never opens either device
and discards the test file. Install a Latin font such as `DejaVu Sans` first.

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features recorder --example room_media_recorder -- --check
```

On Linux, try a temporary recording with FUSE, `gocryptfs`, `fusermount`
and `ffplay` installed. The helper mounts a fresh encrypted directory with
a one-use key, plays the recording once and removes it when the player
closes. Press Ctrl+C during capture to finish early or Q in the player to quit.

```sh
cargo build --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features recorder --example room_media_recorder
scripts/try-room-recording.sh ../roomkit-examples/rust/providers/target/release/examples/room_media_recorder --duration 10
```

For **live subtitles**, supply a local Cohere Transcribe 2 or Nano GGUF.
The example runs transcribe.cpp in process and restricts the transcription
hook to the recorded room. The optional preview and the MP4 both show the
same filtered frames. The captions are part of the image.

```sh
cargo build --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features recorder --example room_media_recorder \
  --features roomkit-providers-transcribe-cpp/vulkan
STT_MODEL=/path/to/model.gguf STT_LANGUAGE=fr STT_BACKEND=vulkan \
  scripts/try-room-recording.sh ../roomkit-examples/rust/providers/target/release/examples/room_media_recorder \
  --duration 30 --subtitles --preview
```

Omit the Vulkan feature and select `STT_BACKEND=cpu` for CPU inference.
Speak in short phrases. After half a second of silence the detector
submits the phrase for recognition. Only subsequent frames show the new
text, so pause before ending the recording. Esc closes the preview and
finishes capture. Omit `--preview` on a headless host.

Speak and clap in view of the camera. Check that you hear the clap when
your hands meet. Similar track durations alone cannot establish lip sync.
Use `--device 1` for a second camera or set `AUDIO_INPUT_DEVICE` to select
a microphone by its device name.

To keep a take, run the binary directly and supply an existing directory
on encrypted storage. **`--encrypted-output` asserts that the volume is
encrypted.** The MP4 plays directly while the volume is mounted.

```sh
../roomkit-examples/rust/providers/target/release/examples/room_media_recorder --encrypted-output /mnt/encrypted --device 0 --duration 10
```

## Verify

```sh
cargo test --locked -p roomkit-providers-ffmpeg
```

The tests use generated frames, including a Python H.264 keyframe followed
by two bare NAL units. They exercise two sessions through a reset, color
ordering, padded plane strides and the public video pipeline. To regenerate
the fixture, follow `scripts/video_capture_requirements.txt` at the workspace
root, then run `make python-video-codecs PYTHON=/path/to/venv/bin/python`.
