"""Capture a RoomKit Decisions exchange through the OpenAI SDK on a fake wire."""

import asyncio
import json
from dataclasses import asdict
from importlib.metadata import version
from pathlib import Path
from secrets import token_hex

import httpx2
from openai import AsyncOpenAI
from roomkit import ChoiceQuestion, OpenAIClassifier, ScoreQuestion, YesNoQuestion

FIXTURE = (
    Path(__file__).resolve().parents[1]
    / "crates/roomkit-providers-openai/tests/fixtures/python_decisions.json"
)


async def main() -> None:
    state = {"text": "Nova, peux-tu déplacer la réunion ?"}
    questions = {
        "finished": YesNoQuestion("Is this complete?", yes="a full thought", no="cut off"),
        "intent": ChoiceQuestion("What is the intent?", {"move": "reschedule", "cancel": "cancel"}),
        "urgency": ScoreQuestion("How urgent?", ("can wait", "soon", "now")),
    }
    response = {
        "model": "gpt-6-luna",
        "usage": {"input_tokens": 124, "output_tokens": 0, "total_tokens": 124},
        "answers": [
            {"name": "finished", "type": "predicate", "probability": 0.997},
            {
                "type": "choice",
                "name": "intent",
                "choice": "move",
                "confidence": 0.9,
                "probabilities": [
                    {"value": "move", "probability": 0.9},
                    {"value": "cancel", "probability": 0.1},
                ],
            },
            {
                "type": "score",
                "name": "urgency",
                "score": 0.4,
                "confidence": 0.6,
                "probabilities": [
                    {"value": 0, "label": "can wait", "probability": 0.8},
                    {"value": 2, "label": "now", "probability": 0.2},
                ],
            },
        ],
    }
    case = {
        "roomkit": version("roomkit"),
        "openai": version("openai"),
        "state": state,
        "response": response,
    }

    def exchange(request: httpx2.Request) -> httpx2.Response:
        case["path"] = request.url.path
        case["request"] = json.loads(request.content)
        return httpx2.Response(200, json=response)

    http = httpx2.AsyncClient(transport=httpx2.MockTransport(exchange))
    async with AsyncOpenAI(
        api_key=token_hex(16), http_client=http, base_url="https://api.openai.com/v1"
    ) as client:
        answers = await OpenAIClassifier(client=client).classify(state, questions)
    case["answers"] = {name: asdict(answer) for name, answer in answers.items()}
    FIXTURE.write_text(json.dumps(case, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
