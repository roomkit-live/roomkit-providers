# Audio telemetry

`AudioTelemetry` copies one continuous PCM track to a streaming HTTP POST.
The receiver needs to accept [mono audio/L16](https://www.rfc-editor.org/rfc/rfc4856#section-2.1.15)
and the `source`, `track` and `offset_ms` query parameters. One receiver is the
**Monitor** tab of [Audio Telemetry Engine](https://github.com/karmishhh/audio-telemetry-engine/blob/main/docs/api.md#monitor-external-audio-over-http).
See the [Python guide](../../guide/python.md#audio-telemetry) for channel taps.

## Rust

Create a track on a Tokio runtime, outside the audio callback. Send frames from
a voice channel, a decoded conference track, a bridge or a custom backend.
A host owns the choice of sessions and tracks it is allowed to publish.

```rust
use roomkit::voice::AudioFrame;
use roomkit_providers_audio_telemetry::{AudioTelemetry, Error};

async fn publish(frames: impl Iterator<Item = AudioFrame>) -> Result<(), Error> {
    let sink = AudioTelemetry::new(
        "http://127.0.0.1:8000/v1/ingest", "demo", "peer", 16000, 0,
    )?;
    for frame in frames {
        if !sink.push_frame(&frame) {
            break;
        }
    }
    sink.close().await
}
```

Feed at capture speed. Use a separate instance for each track or call.
Clones share a queue and an upload. A channel's `add_media_tap` can call
`push_frame(frame)` for the selected session. An outbound callback can call
`push_pcm(data, sample_rate)` for decoded mono 16-bit little-endian PCM.
No audio is written back to RoomKit.

## Wire and lifecycle

- Use the complete HTTP(S) upload URL without credentials, query or fragment.
  The sender connects directly and follows no redirects. Use a trusted receiver,
  HTTPS off loopback and opaque labels (1–64 ASCII letters, digits, dots,
  hyphens or underscores). Only publish authorized audio. The receiver can
  access the audio, and labels can appear in access logs.
- A frame contains signed little-endian PCM of width 1, 2 or 4 bytes.
  RoomKit converts stereo to mono and scales sample width on the worker.
  To preserve two independent signals, split the channels into separate tracks.
  Pass decoded frames, never encoded RTP, Opus, G.711 or container bytes.
- The sample rate is fixed per upload, in Hz. Choose 8000, 11025, 16000,
  22050, 24000, 32000, 44100 or 48000. The sender preserves sample order
  and converts to network byte order. `offset_ms` is the initial position
  on the source timeline. Individual frame timestamps and metadata stay local.
  For an interruption or rate change, start another track with the new offset.
- The first nonempty frame starts the POST. Each push returns immediately
  after enqueueing a copy, before delivery. The queue holds 32 frames, each
  at most 192000 bytes. A rejected frame or overflow ends the upload to avoid
  joining discontinuous signals. On false, stop submitting to this track.
  Continue normal call processing.
- Await `close()` away from the audio callback to drain and check the result.
  Shutdown allows up to three seconds for the receiver. Repeated closes
  return the same result. There are no automatic retries or disk buffers.
