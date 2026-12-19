# Local object detection

`OnnxObjectDetectorFilter` implements RoomKit's `VideoFilterProvider` in Rust.
It reads packed `raw_rgb24` frames on the CPU. It loads a local file through
ONNX Runtime once per filter. No service, model download or Python process
is involved in inference.

## Try the webcam

Choose one export below and review its model card and license before use.
The weights are distributed separately. These exact exports use different
input sizes and different COCO class indices.

| Preset | Export | Resolution | Classes |
| --- | --- | --- | --- |
| `yolo26` | [YOLO26n](https://huggingface.co/onnx-community/yolo26n-ONNX/tree/a8dc7e14743e1cea8ccd493bd99b4c2827de1acf) | 640 × 640 | 80 dense |
| `rf-detr` | [RF-DETR Nano](https://huggingface.co/onnx-community/rfdetr_nano-ONNX/tree/eae21cee0687a91bcf9fa071605c48d7705d2d91) | 384 × 384 | 91 including unused indices |

From the repository root, download the chosen model. For YOLO26n use

```sh
curl -fL https://huggingface.co/onnx-community/yolo26n-ONNX/resolve/a8dc7e14743e1cea8ccd493bd99b4c2827de1acf/onnx/model.onnx -o yolo26n.onnx
echo 'cda08d9440217e243e075ee839f40383c59b3f973e493f9f6c7452922a69436e  yolo26n.onnx' | sha256sum -c -
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webcam --example webcam -- \
  --detector yolo26 --model yolo26n.onnx
```

For RF-DETR Nano use

```sh
curl -fL https://huggingface.co/onnx-community/rfdetr_nano-ONNX/resolve/eae21cee0687a91bcf9fa071605c48d7705d2d91/onnx/model.onnx -o rfdetr_nano.onnx
echo '9cbac6b11ce34a03034e4d5a24cfac5f18632fd6761d1311dd640232088d7fee  rfdetr_nano.onnx' | sha256sum -c -
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webcam --example webcam -- \
  --detector rf-detr --model rfdetr_nano.onnx
```

The [webcam example](../roomkit-providers-local-video/README.md) draws
boxes, labels and scores. Its default is `--every 5 --confidence 0.5`.
Use `--every 1` to analyze every frame, or `--check` to validate the model
without opening a camera. The terminal prints RoomKit's `OnVideoDetection`
notifications. Hold a cup in view, add another, remove both until the boxes
disappear, then bring one back. Expect one cup event on the first appearance
and one on return. A missed detection on an analyzed frame can also rearm it.
The demo has no voice or chat model.

## Follow individual objects

```sh
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webcam --example webcam -- \
  --detector yolo26 --model yolo26n.onnx --track
```

The same flag works with RF-DETR Nano. Hold one cup in view, then bring
in a second cup. Each box gets a number and a color. The terminal prints
one line per new track. Try `--every 1` for fast motion if the CPU can
keep up.

In an application, opt in with `OnnxObjectDetectorFilter::new(config)?.with_tracking()`.
Each entry in `FilterContext.metadata["detections"]` then includes a positive
integer `track_id`. IDs start at 1 per detector and session, and restart
after a session reset. They have no meaning across cameras or sessions.

The filter sends both kinds through `HookTrigger::OnVideoDetection`.

| Event kind | First cup appears | Second cup joins | Both stay visible |
| --- | --- | --- | --- |
| `object` | One category event | None | None |
| `object_track` | One new ID | Another new ID | None |

An `object_track` event carries the frame sequence, label, score, pixel
box in `metadata["box"]` and number in `metadata["track_id"]`. The preview
prints only these events when tracking is on. Without tracking, category
events and detection metadata keep their original form.

Tracks match same-category boxes by overlap and estimated motion in
normalized coordinates. Two consecutive misses are tolerated. A third
retires the track. Skipped frames and failed inferences do not count.
A brief miss can rearm the category while the track still exists.
Fast motion, occlusion and crossings can change or swap IDs. The filter
does not identify people or store biometric features.

## Detect and blur faces

Use the [dynamic YuNet model from OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet).
Download the model and its license once, then run the example offline.

```sh
base=https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet
curl -fL "$base/face_detection_yunet_2026may.onnx" -o yunet.onnx
curl -fL https://raw.githubusercontent.com/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/LICENSE -o yunet.LICENSE
echo 'ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0  yunet.onnx' | sha256sum -c -
cargo run --manifest-path ../roomkit-examples/rust/providers/Cargo.toml --locked --release --features webcam --example webcam -- \
  --detector yunet --model yunet.onnx --track --blur-faces
```

Omit `--blur-faces` to see the unmodified faces with tracking boxes.
Omit `--track` to show the boxes without IDs. The `face` label follows the
same category and track event rules as other objects. No identity or
face embedding is produced.

```rust
use roomkit_providers_object_detection::{OnnxObjectDetectorFilter, YuNetConfig};

let mut config = YuNetConfig::new("yunet.onnx");
config.blur_faces = true;
let filter = OnnxObjectDetectorFilter::yunet(config)?.with_tracking();
```

Install this filter in `VideoPipelineConfig.filters` before stages that
need redacted images. The camera still captures the original. The filter
changes the RGB pixels delivered downstream, including the channel's media
taps and recorder. The preview draws its boxes on the processed image.
In an application, `draw_boxes` and `blur_faces` default to false.

YuNet runs on every frame by default with a score threshold of 0.65.
It preserves the aspect ratio, scales large inputs down to a maximum side
of 640 pixels and pads to multiples of 32. Blur rejects `--every` above 1.
Masks extend beyond the face box and cover up to two missed observations
using the last position and projected motion. These extra masks do not
produce detections. If processing fails in blur mode, the filter logs a
warning and supplies black pixels. An invalid model prevents startup.

**Blur does not guarantee anonymity.** A face the model misses, a rapid
movement or an occlusion can leave a face visible. Check the processed
output before sharing or recording it.

## Use the object filter

```rust
use roomkit::video::VideoPipelineConfig;
use roomkit_providers_object_detection::{ObjectDetectorConfig, OnnxObjectDetectorFilter};
use std::sync::Arc;

let mut config = ObjectDetectorConfig::yolo26("yolo26n.onnx");
config.every_n_frames = 5;
config.classes = Some(["cup".to_owned(), "person".to_owned()].into());
let detector = OnnxObjectDetectorFilter::new(config)?;
let pipeline = VideoPipelineConfig {
    filters: vec![Arc::new(detector)],
    ..Default::default()
};
```

Pass this pipeline in `VideoChannelOptions`. By default the filter analyzes
every frame and leaves pixels unchanged. Set `draw_boxes` to include the
overlay in the processed frame. Downstream stages can read all boxes in
`FilterContext.metadata["detections"]` and categories in `labels_detected`.
Boxes use pixel edges `[left, top, right, bottom]` with exclusive right and
bottom edges. Each session has its own history. Skipped frames reuse the
last successful result. A resolution change forces a fresh observation.

For a compatible custom model, set `side` and `labels` to match the export.
Inputs are bilinearly resized RGB floats in [0, 1], shaped `[1,3,side,side]`
and named `pixel_values`. Outputs are normalized center/size boxes
`pred_boxes [1,N,4]` and raw class scores `logits [1,N,C]`. The decoder
uses the largest sigmoid score for each query. Other layouts, including
single-output Ultralytics exports, need a different decoder.

## Check real weights offline

Set `YOLO26_ONNX`, `RF_DETR_ONNX` and `YUNET_ONNX` to the files above. Set `BUS_JPEG` to a
local copy of the Ultralytics bus example with pedestrians. No test
opens the camera or downloads an asset.

```sh
cargo test --locked -p roomkit-providers-object-detection local_exports -- --ignored
cargo test --locked -p roomkit-providers-local-video camera_replay -- --ignored
cargo test --locked -p roomkit-providers-local-video yunet_blurs -- --ignored
```
