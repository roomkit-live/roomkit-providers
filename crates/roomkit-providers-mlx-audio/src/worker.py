"""Private MLX Audio runtime. Only framed responses go to the parent."""

import json
import os
import struct
import sys
from pathlib import Path

# Keep Python and native progress messages off the binary response channel.
output = os.fdopen(os.dup(sys.stdout.fileno()), "wb")
os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["TRANSFORMERS_OFFLINE"] = "1"


def write(message):
    payload = json.dumps(message, ensure_ascii=False).encode("utf-8")
    output.write(struct.pack("<I", len(payload)))
    output.write(payload)
    output.flush()


def main(directory, mode, limit, word_timestamps):
    try:
        import numpy as np
        from mlx_audio.stt import load
    except ImportError:
        write({"error": "runtime"})
        return

    try:
        model_dir = Path(directory).resolve(strict=True)
        config = json.loads((model_dir / "config.json").read_text(encoding="utf-8"))
        if config.get("model_type") != "cohere_asr_v2":
            write({"error": "architecture"})
            return
        model = load(model_dir)
        options = {"sample_rate": 16000, "transcript_mode": mode}
        if word_timestamps:
            options["word_timestamps"] = True
        # Force the lazy weights and first Metal kernels before the first utterance.
        model.generate(np.zeros(16000, dtype=np.float32), language="auto", max_tokens=4, **options)
    except Exception:
        write({"error": "model"})
        return
    write({"ready": True})
    source = sys.stdin.buffer
    while line := source.readline(256):
        header = json.loads(line)
        size = header["bytes"]
        if not 0 < size <= 960000 or size % 2:
            return
        pcm = source.read(size)
        if len(pcm) != size:
            return
        try:
            audio = np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768
            result = model.generate(audio, language=header["language"], max_tokens=limit, **options)
            # Cohere's language field echoes the prompt, including "auto".
            message = {"text": result.text.strip()}
            if word_timestamps:
                message["words"] = [
                    {"word": item["word"], "start": float(item["start"]), "end": float(item["end"])}
                    for segment in result.segments
                    for item in segment.get("words", [])
                ]
            write(message)
        except Exception:
            write({"error": "inference"})
            return


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4] == "true")
