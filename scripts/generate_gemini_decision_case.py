"""Capture a Decision 2 exchange through RoomKit and the Google SDK on a fake wire."""

import asyncio
import json
from dataclasses import asdict
from importlib.metadata import version
from pathlib import Path
from secrets import token_hex

import httpx2
from google import genai
from roomkit import ChoiceQuestion, GeminiClassifier, ScoreQuestion, YesNoQuestion

FIXTURE = (
    Path(__file__).resolve().parents[1]
    / "crates/roomkit-providers-gemini/tests/fixtures/python_decisions.json"
)


async def main() -> None:
    state = {"text": "Nova, peux-tu déplacer la réunion ?"}
    questions = {
        "addressed": YesNoQuestion("Is this addressed to Nova?"),
        "finished": YesNoQuestion("Is this complete?", yes="a full thought", no="cut off"),
        "intent": ChoiceQuestion("What is the intent?", {"move": "reschedule", "cancel": "cancel"}),
        "urgency": ScoreQuestion("How urgent?", ("can wait", "soon", "now")),
    }
    response = {
        "usage": {"total_input_tokens": 124, "total_output_tokens": 0, "total_tokens": 124},
        "answers": {
            "addressed": {"type": "noul", "noul": 0.997, "confidence": 0.997},
            "finished": {"type": "noul", "noul": 1.0, "confidence": 1.0},
            "intent": {
                "type": "choice",
                "choice": "move",
                "confidence": 0.9,
                "probabilities": {"move": 0.9, "cancel": 0.1},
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
        "google-genai": version("google-genai"),
        "state": state,
        "response": response,
    }

    def exchange(request: httpx2.Request) -> httpx2.Response:
        case["path"] = request.url.path
        case["request"] = json.loads(request.content)
        return httpx2.Response(200, json=response)

    async with httpx2.AsyncClient(transport=httpx2.MockTransport(exchange)) as http:
        client = genai.Client(api_key=token_hex(16), http_options={"httpx_async_client": http})
        classifier = GeminiClassifier(client=client, model="gemini-decision-2")
        answers = await classifier.classify(state, questions)
    case["answers"] = {name: asdict(answer) for name, answer in answers.items()}
    FIXTURE.write_text(json.dumps(case, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    asyncio.run(main())
