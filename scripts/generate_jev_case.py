"""Capture the RoomKit Python classifier's System One exchange without a service."""

import asyncio
import json
from dataclasses import asdict
from importlib.metadata import version
from pathlib import Path
from secrets import token_hex

import httpx2
from roomkit import ChoiceQuestion, JevClassifier, ScoreQuestion, YesNoQuestion
from typesafe_sdk import AsyncTypeSafeClient

FIXTURE = (
    Path(__file__).resolve().parents[1] / "crates/roomkit-providers-jev/tests/fixtures/python.json"
)


async def main() -> None:
    model = "test-model"
    state = {"text": "Claude, can the meeting wait?"}
    questions = {
        "addressed": YesNoQuestion("Is this addressed to Claude?"),
        "finished": YesNoQuestion("Is the thought complete?", yes="a full thought"),
        "intent": ChoiceQuestion(
            "What is the intent?", {"schedule": "set a time", "cancel": "cancel"}
        ),
        "urgency": ScoreQuestion("How urgent?", ("can wait", "soon", "now")),
    }
    response = {
        "model": model,
        "usage": {"input_tokens": 12, "output_tokens": 5},
        "answers": {
            "addressed": {"type": "noul", "noul": 0.95},
            "finished": {"type": "noul", "noul": 0.8},
            "intent": {
                "type": "choice",
                "choice": "schedule",
                "confidence": 0.8,
                "probabilities": {"schedule": 0.9, "cancel": 0.1},
            },
            "urgency": {
                "type": "score",
                "score": 0.4,
                "confidence": 0.6,
                "legend": {"0": "can wait", "1": "soon", "2": "now"},
                "probabilities": {"0": 0.8, "2": 0.2},
            },
        },
    }
    case = {
        "roomkit": version("roomkit"),
        "typesafe-sdk": version("typesafe-sdk"),
        "response": response,
    }

    def exchange(request: httpx2.Request) -> httpx2.Response:
        case["request"] = json.loads(request.content)
        return httpx2.Response(200, json=response)

    async with AsyncTypeSafeClient(
        api_key=token_hex(16), transport=httpx2.MockTransport(exchange)
    ) as client:
        classifier = JevClassifier(model=model, client=client)
        answers = await classifier.classify(state, questions)
    case["answers"] = {name: asdict(answer) for name, answer in answers.items()}
    FIXTURE.write_text(json.dumps(case, indent=2) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
