# Deepgram speech recognition

`DeepgramSttProvider` implements RoomKit’s `SttProvider` for batch and streaming recognition.
A stream returns partial and final transcripts. The language on a result comes from Deepgram.

To transcribe the default microphone, export `DEEPGRAM_API_KEY` and run the example.

```sh
STT_LANGUAGE=fr cargo run -p roomkit-providers-deepgram --features microphone --example stt_deepgram_mic
```

Press Ctrl+C to finish and receive the final words. To use recorded input, append
`-- --pcm speech.pcm`. The file must contain mono signed 16-bit little-endian PCM at 16 kHz.
