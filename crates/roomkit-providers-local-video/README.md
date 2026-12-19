# Local video

[LocalVideoBackend](src/backend.rs) captures a webcam in the Rust process with
[Nokhwa](https://docs.rs/nokhwa/). It implements RoomKit's `VideoBackend`.
The camera is an input. The optional preview belongs to the
[webcam example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/providers/media/webcam.rs).

Add `--detector yolo26 --model PATH` or `--detector rf-detr --model PATH` for [local object detection](../roomkit-providers-object-detection/README.md) with per-session appearance events.
Add `--track` to follow individual boxes. Show one cup and then a second cup while keeping the first in view. Each gets a number and a line in the terminal. Move the cups slowly to follow their numbers.

For [local face detection](../roomkit-providers-object-detection/README.md#detect-and-blur-faces), use `--detector yunet --model PATH --track`.
Add `--blur-faces` to blur the processed channel frames, including those sent to media taps. This requires analysis of every frame. An undetected face can remain visible.

## Mask a detected category

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webcam --example webcam -- \
  --detector yolo26 --model /path/to/yolo26n.onnx \
  --censor person --watermark 'TEST {timestamp} #{frame}'
```

Enter the frame to see the entire preview turn black. The watermark stays
visible. Leave the frame to restore the image once the label clears.
With `--censor` the detector defaults to every frame. Sampling less frequently
can delay masking, and missed detections can leave people visible.
Use `--watermark TEXT` alone to skip detection. Both options use the
[overlay provider](../roomkit-providers-overlay/README.md#mask-frames-and-add-a-watermark).

## Try a camera

On Linux the capture build needs libclang and the Video4Linux headers.
The preview uses X11 or XWayland. Grant your application camera access on
the host. From the repository root run

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webcam --example webcam
```

Press Escape, close the window or press Ctrl+C to leave. The example opens
the default camera, creates no recording and sends no frames over the network.
The window displays the latest frame from the channel's media tap.
Use a different camera and request a particular mode with

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --features webcam --example webcam -- --device 1 --width 1280 --height 720 --fps 30
```

To check a real camera without a display, add `--headless --frames 60`.
To check the room lifecycle and the display's pixel order without accessing
a camera or window, use `--check`. Run `cargo test --locked -p roomkit-providers-local-video`
for the capture loop and the complete path through the channel with a synthetic source.

## Use the backend

`LocalVideoOptions` has the same defaults as RoomKit Python's webcam backend.

| Option | Default | Meaning |
| --- | --- | --- |
| `device` | 0 | Native camera index |
| `width` | 640 | Requested width in pixels |
| `height` | 480 | Requested height in pixels |
| `fps` | 30 | Requested frames per second |

Pass an `Arc<LocalVideoBackend>` to `VideoChannel::new`. Register a media tap on
the channel for processed frames, then register and attach the channel.
`kit.join` creates the session. Call `camera.start_capture(&session).await`
to open the device. Repeating the call while capturing has no effect.

Session metadata holds the requested mode. The device selects the nearest
supported resolution and then the closest frame rate on Linux and Windows.
On macOS the camera uses the requested resolution if available, or its
first compatible format. Capture is paced at most at the requested rate. Use the dimensions
on each `raw_rgb24` frame when reading its packed RGB bytes. The first frame
of the session has sequence zero. Each start produces a keyframe.
Sequence numbers continue across pauses and timestamps measure elapsed
milliseconds since the session was created.

Ready callbacks run in the calling task. Frame and disconnect callbacks run
on the device thread. Keep them short and hand off expensive work
to a bounded queue. A device read failure ends the session and notifies
disconnect listeners. `stop_capture` releases the camera and keeps the session
available for a restart. A blocked native read can delay release. After three
seconds the stop returns an error and the worker discards any late frame.
`kit.leave` disconnects the session. Close the kit to release all sessions.

## Offline checks

Run `cargo test -p roomkit-providers-local-video` without a camera. The tests
replay a Python session with a simulated camera, a pause and a read failure.
To refresh the fixture from a clean RoomKit checkout, use the environment in
`scripts/http_capture_requirements.txt` and run `make python-local-video PYTHON=/path/to/python`.
