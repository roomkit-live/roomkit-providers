# Apple Vision OCR

Use AppleVisionOcr as a RoomKit VisionProvider on macOS. The Rust provider
accepts packed raw_rgb24 frames and returns text plus blocks in top-left
image pixels. It owns one local worker per provider and drops an interrupted
exchange before the next frame. The embedded Swift bridge invokes Vision
through the Xcode command line tools. No Python runtime or network is needed.

Call warmup before listening and close at the end of the session.
