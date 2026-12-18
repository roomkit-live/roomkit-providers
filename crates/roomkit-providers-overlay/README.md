# Video overlays

The Rust provider supplies three native renderers for the RoomKit RGB24
filter. Text and table rendering require a system font with Latin glyphs
such as `DejaVu Sans`. PNG and JPEG data are decoded in memory.

## Live subtitles

Use a dedicated filter per room. Setting `room_id` selects transcription
input. Reusing that filter on another room's camera would share the
rendered output. Without a selector, the manager follows all rooms.

```rust
use roomkit::{ChannelError, RoomKit, model::RoomId, video::{SubtitleManagerOptions, VideoPipelineConfig}};
use roomkit_providers_overlay::subtitle_overlay;

fn captions(kit: &RoomKit, room: RoomId) -> Result<VideoPipelineConfig, ChannelError> {
    let filter = subtitle_overlay(kit, None, SubtitleManagerOptions {
        room_id: Some(room),
        ..Default::default()
    })?;
    Ok(VideoPipelineConfig { filters: vec![filter], ..Default::default() })
}
```

Install this pipeline on the camera channel. Voice, realtime or conference
transcriptions update the text layer. The default window holds the last two
utterances. The renderer wraps them to the current camera width and keeps the
latest lines visible. A reset discards the old window. To also control text
manually, create a `SubtitleManager` with a filter containing a
`TextOverlayRenderer`.

See the [local recording demo](../roomkit-providers-ffmpeg/README.md#record-and-replay-a-microphone-and-webcam)
for a microphone, live preview and MP4 with embedded captions.

## Layers

Register renderers with `OverlayFilter::new` or `register_renderer`.
Add a layer with `add_overlay` and use `update_overlay` to change individual
fields. All positions support alpha blending and clipping. Higher z orders
draw last. Colors are RGB triples of bytes.

| Renderer | Overlay type | Content and style |
| --- | --- | --- |
| `TextOverlayRenderer` | `text` | Multiline text. Set `font_scale`, `thickness`, `padding`, `line_spacing`, `color` and `bg_color` (null for transparency). |
| `ImageOverlayRenderer` | `image` | Encoded PNG or JPEG bytes. Set `width` or `height` to preserve aspect ratio, or both for exact sizing. |
| `RichOverlayRenderer` | `rich` | Text or a JSON string such as `{"headers":["Item","Count"],"rows":[["Books",3]]}`. Set `width`, `font_size`, `padding`, `line_spacing`, colors, `table_border_color` and `table_header_bg`. |

A patch can have at most 16,777,216 pixels and 8,192 pixels per side.
Encoded images are limited to 32 MiB and text to 64 KiB. Glyph metrics
depend on the installed font.
