# RoomKit Smart Turn

Run Pipecat's Smart Turn v3.2 CPU model in-process after local speech recognition. A short pause can keep the caller's turn open until the next utterance. RoomKit handles the silence wait and interruptions.

Install the CPU export with `cargo run --release --locked -p roomkit-providers-local-models -- download smart-turn-v3.2-cpu`, or supply the path to the [model](https://huggingface.co/pipecat-ai/smart-turn-v3). The crate links the same CPU ONNX Runtime as the RoomKit Sherpa providers.

```rust
use std::sync::Arc;
use roomkit::voice::pipeline::{AudioPipelineConfig, EnergyVadProvider};
use roomkit_providers_smart_turn::{SmartTurnConfig, SmartTurnDetector};

let pipeline = AudioPipelineConfig {
    vad: Some(Arc::new(EnergyVadProvider::default())),
    turn_detector: Some(Arc::new(SmartTurnDetector::new(
        SmartTurnConfig::new("smart-turn-v3.2-cpu.onnx"),
    )?)),
    ..Default::default()
};
```

The default threshold is 0.5. The detector runs on one CPU thread and uses the last eight seconds of mono speech. With continuous STT and no audio in the turn context, it accepts the endpoint by default.
