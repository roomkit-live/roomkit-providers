"""Isolated, local-only DuplexKit engine. One JSON line per command and reply."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path
from types import ModuleType


def load(config):
    # Only load the KV engine. DuplexKit's package initializers import its own
    # audio stack, which can load a second OpenMP runtime beside llama.cpp.
    for name in ("duplex_kit", "duplex_kit.audio", "duplex_kit.llm"):
        module = ModuleType(name)
        module.__path__ = [str(Path(config["kit"]) / name.replace(".", "/"))]
        sys.modules[name] = module

    from duplex_kit.llm.streaming_kv_brain import StreamingKVBrain

    def no_service(*args, **kwargs):
        raise RuntimeError("External ASR disabled")

    return StreamingKVBrain(
        model_path=config["model"],
        shim_path=config["library"],
        n_ctx=config["context_size"],
        force_text_audio=True,
        llama_dir="",
        asr_transcribe_fn=no_service,
        asr_language="fr",
        system_template=config["template"],
    )


def execute(brain, request, config):
    op = request["op"]
    text = request.get("text", "")
    if op == "reset":
        brain.reset_session(persona_prompt=text)
    elif op == "preview":
        brain.turn_push_probe(text=text)
    elif op == "answer":
        brain.turn_push_probe(text=text)
        for event in brain.turn_speak_stream(
            max_tokens=config["max_tokens"], temperature=config["temperature"]
        ):
            if event["event"] == "done":
                return event["text"]
        raise RuntimeError("Missing answer")
    elif op == "overlap":
        # DuplexKit snapshots this split at overlap_begin. Each probe carries
        # a cumulative hypothesis, so replay it against the updated snapshot.
        if brain.overlap_active:
            brain.overlap_end()
        brain.overlap_begin(ai_spoken=request["heard"], ai_remaining=request["rest"])
        result = brain.overlap_push_probe(text=text)
        return result.get("action") or "HOLD"
    elif op == "end_overlap":
        if brain.overlap_active:
            brain.overlap_end()
    elif op == "sync":
        if not brain.turn_sync_interrupt("YIELD", spoken_text=text)["ok"]:
            raise RuntimeError("Cannot trim interrupted speech")
    elif op == "cancel":
        brain.turn_cancel()
    else:
        raise ValueError(op)
    return ""


def main():
    out = os.fdopen(os.dup(sys.stdout.fileno()), "w", encoding="utf-8")
    os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
    config = json.loads(sys.stdin.readline())
    brain = load(config)
    try:
        print(json.dumps("ready"), file=out, flush=True)
        for line in sys.stdin:
            answer = execute(brain, json.loads(line), config)
            print(json.dumps(answer), file=out, flush=True)
    finally:
        brain.close()


if __name__ == "__main__":
    main()
