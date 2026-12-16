"""Apply the Nemotron 3.5 Decision template and score labels on MLX Metal."""

import json
import os
import struct
import sys
from pathlib import Path


def load(directory):
    import mlx.core as mx
    from mlx_lm.utils import load_model
    from transformers import AutoTokenizer
    from transformers.decision import DecisionConfig, Question, label_token_ids

    if not mx.metal.is_available():
        raise RuntimeError("metal")
    architecture = json.loads((directory / "config.json").read_text())
    settings = json.loads((directory / "decision.json").read_text())
    if (
        architecture.get("model_type") != "ministral3"
        or "NemotronForDecision" not in architecture.get("architectures", [])
        or architecture.get("is_causal") is not False
        or settings.get("decision_attention_layout") != "state_sees_own_question"
    ):
        raise ValueError("architecture")

    template = (directory / "decision_template.jinja").read_text(encoding="utf-8")
    config = DecisionConfig(
        labels=settings["labels"],
        temperature=settings["temperature"],
        noul_options=settings["noul_options"],
    )
    tokenizer = AutoTokenizer.from_pretrained(
        directory, local_files_only=True, trust_remote_code=False
    )
    model, _ = load_model(directory, trust_remote_code=False)
    readout = settings["readout_token_id"]
    separator = settings["state_end_token_id"]
    limit = min(settings["max_input_tokens"], architecture["max_position_embeddings"])

    def render(part, content):
        return tokenizer.apply_chat_template(
            [{"role": "user", "content": ""}],
            chat_template=template,
            decision_part=part,
            decision_content=content,
            sanitize_control_tokens=True,
            tokenize=True,
            return_dict=False,
            add_generation_prompt=False,
        )

    def classify(request):
        questions = request["questions"]
        if not 1 <= len(questions) <= settings["max_questions"]:
            raise ValueError("questions")
        # Keep the outer object open. Insert the separator as a token, never
        # as user-controlled text, between state and the question fields.
        state = json.dumps({"state": request["state"]}, ensure_ascii=False)[:-1]
        prefix = render("state", state) + [separator]
        answers = {}
        for name, raw in questions.items():
            q = Question.from_request(name, raw, config)
            if not name or len(q.options) < 2 or not all(q.options):
                raise ValueError("question name or options")
            if q.type == "noul":
                defaults = {
                    "false": "No, the condition does not hold.",
                    "true": "Yes, the condition holds.",
                }
                q.descriptions = [
                    (raw.get("criteria") or {}).get(key, defaults[key]) for key in q.options
                ]
            options = [
                {"code": code, "label": key, "meaning": meaning}
                for code, key, meaning in zip(q.labels, q.options, q.descriptions, strict=True)
            ]
            fields = json.dumps(
                {"question": q.instructions, "options": options}, ensure_ascii=False
            )
            tokens = prefix + render("question", ", " + fields[1:])
            if len(tokens) > limit:
                raise OverflowError("context")
            if tokens[-1] != readout or tokens.count(readout) != 1 or tokens.count(separator) != 1:
                raise ValueError("control tokens")
            candidates = label_token_ids(tokenizer, tuple(q.labels))
            # The normal generation path would add a causal mask. The trained
            # readout attends to the complete state and its own question.
            hidden = model.model.embed_tokens(mx.array([tokens]))
            for layer in model.model.layers:
                hidden = layer(hidden, mask=None, cache=None)
            logits = model.lm_head(model.model.norm(hidden[:, -1:, :]))[0, 0]
            scores = logits[mx.array(candidates)].astype(mx.float32)
            probabilities = mx.softmax(scores / config.temperature[q.type]).tolist()
            answers[name] = q.answer(probabilities)
        return {"model": request["model"], "usage": {}, "answers": answers}

    return classify


def main(directory):
    # Keep imports, progress reports and library diagnostics off the pipe.
    output = os.fdopen(os.dup(sys.stdout.fileno()), "wb")
    os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    os.environ["TOKENIZERS_PARALLELISM"] = "false"

    def send(value):
        data = json.dumps(value, allow_nan=False).encode("utf-8")
        output.write(struct.pack("<I", len(data)))
        output.write(data)
        output.flush()

    try:
        classify = load(Path(directory).resolve(strict=True))
    except ImportError:
        send({"error": "runtime"})
        return
    except Exception as error:
        code = str(error) if str(error) in ("architecture", "metal") else "model"
        send({"error": code})
        return
    send({"ready": True})
    for line in sys.stdin.buffer:
        try:
            send(classify(json.loads(line)))
        except OverflowError:
            send({"error": "context"})
        except ValueError:
            send({"error": "input"})
        except Exception:
            send({"error": "inference"})
            return


if __name__ == "__main__":
    main(sys.argv[1])
