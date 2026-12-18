# RoomKit voice and iMessage demo

The local agent runs on the Mac. RoomKit's VoiceChannel runs Ten VAD, French
Kroko transcription and Phonon synthesis. Its AIChannel calls a local
llama.cpp model. A separate demo uses the same model with IMessageChannel.
Neither demo needs conferencing software, a cloud inference account or a
Chert account for local testing.

## Run from the repository root

```sh
./examples/chert/run
./examples/chert/run --messages --text "Quelle est la capitale de la France ?"
```

The first command opens the microphone until Ctrl+C. Speak French after the
prompt. The second uses a mock iMessage provider and checks that replaying the
same input produces just one reply. Both print the local dialogue.

To run without recording or playing anything, supply a single spoken turn in
a mono PCM16 WAV file at 16 kHz (30 seconds maximum). The command writes a
24 kHz WAV of the assistant's answer. Only the audio device is simulated.

```sh
say -v Amélie -o /tmp/question.wav --data-format=LEI16@16000 'Quelle est la capitale de la France ?'
./examples/chert/run --wav /tmp/question.wav --out /tmp/reply.wav
```

## Recreate the local environment

Use a sibling RoomKit Python checkout with `IMessageChannel` and install
`llama-server` on PATH. Build the [local wheel](../../guide/python.md#installation)
with the [Chert binding](../../guide/chert/python.md#choose-the-python-implementation)
and install it in the demo environment from this repository.

```sh
uv venv --python 3.13 .venv/chert
make python-wheel
uv pip install --python .venv/chert/bin/python -e '../roomkit[local-audio,sherpa-onnx]' dist/roomkit_providers-*.whl
.venv/chert/bin/python -m roomkit.local_models download ten-vad zipformer-fr-kroko-2025-08-06
```

For development the launcher first checks for a native extension in
`.venv/chert-native/roomkit_providers`, then `python/roomkit_providers`.
Otherwise it loads the installed wheel.

Set `LLM_MODEL` to the path of a local GGUF instruction model. By default the
launcher looks for the cached jpacifico Chocolatine 3B Instruct DPO Revised
Q4_K_M model. Cache [Gradium Phonon 40M FR](https://huggingface.co/gradium/phonon-40m-fr)
before use. Its weights have a noncommercial licence. See the
[Phonon guide](../../crates/roomkit-providers-phonon/README.md) for model setup.
Set `ROOMKIT_PYTHON` to use another interpreter.

## Connect a private trial for text

Only use this demo on a trial with **one** verified tester. The Shared inbox
identifies the sender by four digits. It cannot authenticate a person.
Do not use this for private account actions or confidential replies.

Use the [existing Chert CLI onboarding](https://app.chert.dev/skills.md) on
the original project. The verification code must originate from the phone
number over iMessage. Set `CHERT_PROJECT_ID`, `CHERT_LINE_ID` and
`CHERT_VERIFIED_PHONE` (E.164) privately. Put the project key in
`~/.secrets/chert` or set `CHERT_KEY_FILE` to its path.

**The next command sends real AI replies** to new incoming texts until
Ctrl+C. Start only with the tester's consent. It skips messages already
present at startup and reads the latest 50 messages every five seconds.
The trial only permits replies within the 24-hour window. For any
uncertain result check the Chert dashboard before sending again.

```sh
./examples/chert/run --messages --reply-live
```

## FaceTime audio

The microphone demo does not answer FaceTime. Chert lists
[direct audio WebSocket transport](https://docs.chert.dev/facetime/capabilities)
as experimental per line. Its [SDK notes](https://github.com/cherthq/sdk/blob/main/llms.txt)
also flag hosted availability. Confirm access on the existing line and
obtain Chert's signed incoming-call webhook, token handshake, audio encoding,
framing, readiness and hangup specifications before accepting calls.
The adapter should be a RoomKit VoiceBackend passed to `start` in
`agent.py`. Use one room per call. No public endpoint is started here.
