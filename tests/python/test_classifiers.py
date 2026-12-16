"""Decision providers use RoomKit's types and send a whole batch together."""

from __future__ import annotations

import asyncio
import json
import os
import sys
import tempfile
import unittest
from unittest.mock import patch

from pydantic import SecretStr
from roomkit import classifiers
from roomkit.providers.llamacpp import LlamaCppConfig as OriginalConfig
from roomkit_providers.classifiers import (
    Answers,
    ChoiceQuestion,
    ClassifierError,
    LLMClassifier,
    MockClassifier,
    ScoreQuestion,
    YesNoQuestion,
)
from roomkit_providers.classifiers.gemini import GeminiClassifier
from roomkit_providers.classifiers.jev import JevClassifier
from roomkit_providers.classifiers.llamacpp import LlamaCppClassifier
from roomkit_providers.classifiers.mlx import MLXClassifier
from roomkit_providers.classifiers.openai import OpenAIClassifier
from roomkit_providers.classifiers.system_one import SystemOneClassifier
from roomkit_providers.llm.llamacpp import LlamaCppConfig

MODEL = "nvidia/NVIDIA-Nemotron-3.5-Decision-8B-BF16"
QUESTIONS = {
    "done": YesNoQuestion("Is the caller finished?", yes="complete", no="interrupted"),
    "route": ChoiceQuestion("Where?", {"order": "sales", "issue": "support"}),
    "priority": ScoreQuestion("How soon?", ("later", "soon", "now")),
}
STATE = {"turns": ["Veuillez annuler la commande."]}


class Classifiers(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.requests = []
        self.answers = {
            "done": {"type": "noul", "noul": 0.97},
            "route": {
                "type": "choice",
                "choice": "order",
                "confidence": 0.91,
                "probabilities": {"order": 0.91, "issue": 0.09},
            },
            "priority": {
                "type": "score",
                "score": 1,
                "confidence": 0.7,
                "probabilities": {"0": 0.28, "1": 0.32, "2": 0.40},
            },
        }

        async def respond(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
            try:
                line = await reader.readline()
                headers = {}
                while (header := await reader.readline()).strip():
                    key, value = header.decode().split(":", 1)
                    headers[key.lower()] = value.strip()
                body = json.loads(await reader.readexactly(int(headers["content-length"])))
                self.requests.append((line, headers, body))
                response = json.dumps(
                    {
                        "model": body["model"],
                        "usage": {"input_tokens": 30, "output_tokens": 0},
                        "answers": self.answers,
                    }
                ).encode()
                writer.write(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n"
                    + f"Content-Length: {len(response)}\r\n\r\n".encode()
                    + response
                )
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()

        server = await asyncio.start_server(respond, "127.0.0.1", 0)
        self.addAsyncCleanup(server.wait_closed)
        self.addCleanup(server.close)
        self.base = f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}"

    async def test_nemotron_batches_all_three_kinds_and_keeps_the_original_state(self) -> None:
        with patch.dict(os.environ, TYPESAFE_API_KEY="unrelated", TYPESAFE_DEFAULT_MODEL="unused"):
            async with SystemOneClassifier(self.base, model=MODEL) as classifier:
                self.assertIsInstance(classifier, classifiers.Classifier)
                answers = await classifier.classify(STATE, QUESTIONS)
        self.assertIsInstance(answers, Answers)
        self.assertEqual(answers.yes("done"), 0.97)
        self.assertEqual(answers.choice("route"), "order")
        self.assertEqual(answers["route"].probabilities["issue"], 0.09)
        self.assertAlmostEqual(answers.score("priority"), 1.12)
        self.assertEqual(answers["priority"].probabilities, (0.28, 0.32, 0.40))
        [(line, headers, sent)] = self.requests
        self.assertEqual(line, b"POST /v1/systemone HTTP/1.1\r\n")
        self.assertNotIn("authorization", headers)
        self.assertEqual(sent["model"], MODEL)
        self.assertEqual(sent["state"], STATE)
        self.assertEqual(list(sent["questions"]), list(QUESTIONS))
        self.assertEqual(
            sent["questions"]["done"]["criteria"], {"true": "complete", "false": "interrupted"}
        )
        self.assertEqual(sent["questions"]["priority"]["criteria"], ["later", "soon", "now"])
        with self.assertRaisesRegex(ClassifierError, "closed"):
            await classifier.classify(STATE, QUESTIONS)

    async def test_jev_uses_its_own_model_token_and_reported_score(self) -> None:
        self.answers["priority"]["legend"] = {"0": "later", "1": "soon", "2": "now"}
        with patch.dict(os.environ, TYPESAFE_BASE_URL=self.base):
            async with JevClassifier(SecretStr("test-token"), model="jev-local") as classifier:
                answers = await classifier.classify("Please help", QUESTIONS)
        self.assertEqual(answers.score("priority"), 1)
        [(_, headers, sent)] = self.requests
        self.assertEqual(headers["authorization"], "Bearer test-token")
        self.assertEqual(sent["model"], "jev-local")

    async def test_one_bad_answer_fails_the_batch(self) -> None:
        self.answers["route"]["choice"] = "unknown"
        async with SystemOneClassifier(
            self.base, model=MODEL, api_key="private-test-key"
        ) as classifier:
            with self.assertRaises(ClassifierError):
                await classifier.classify("Help", QUESTIONS)
            with self.assertRaises(ClassifierError):
                await classifier.classify([float("nan")], QUESTIONS)
        [(_, headers, _)] = self.requests
        self.assertEqual(headers["authorization"], "Bearer private-test-key")

    async def test_hosted_classifiers_validate_content_and_state_locally(
        self,
    ) -> None:
        for provider in (OpenAIClassifier, GeminiClassifier):
            with self.subTest(provider=provider):
                with self.assertRaises(ValueError):
                    provider("bad\nkey")
                with self.assertRaises(ValueError):
                    provider("unused", timeout=0)
                async with provider("unused") as classifier:
                    with self.assertRaises(ClassifierError):
                        await classifier.classify_content([], QUESTIONS)
                    with self.assertRaises(ClassifierError):
                        await classifier.classify(STATE, {})
                with self.assertRaisesRegex(ClassifierError, "closed"):
                    await classifier.classify(STATE, QUESTIONS)
        self.assertEqual(self.requests, [])

    async def test_managed_model_is_lazy_and_both_config_types_work(self) -> None:
        for config in (OriginalConfig, LlamaCppConfig):
            async with LlamaCppClassifier(config(model="local.gguf")) as classifier:
                self.assertIsInstance(classifier, classifiers.Classifier)
        self.assertEqual(self.requests, [])

    async def test_mlx_is_lazy_and_reports_startup_failure_locally(self) -> None:
        with tempfile.TemporaryDirectory() as model:
            with self.assertRaises(ValueError):
                MLXClassifier(model, "python3")
            async with MLXClassifier(model, sys.executable) as classifier:
                self.assertIsInstance(classifier, classifiers.Classifier)
                with self.assertRaisesRegex(ClassifierError, "MLX|mlx"):
                    await classifier.start()
            with self.assertRaisesRegex(ClassifierError, "closed"):
                await classifier.classify(STATE, QUESTIONS)
        self.assertEqual(self.requests, [])

    def test_independent_classifiers_and_types_are_roomkits(self) -> None:
        self.assertIs(LLMClassifier, classifiers.LLMClassifier)
        self.assertIs(MockClassifier, classifiers.MockClassifier)
        self.assertIs(Answers, classifiers.Answers)
        with self.assertRaises(ValueError):
            SystemOneClassifier(model=MODEL)
        with self.assertRaises(ValueError):
            SystemOneClassifier(self.base)


@unittest.skipUnless(os.getenv("CLASSIFIER") == "mlx", "set CLASSIFIER=mlx for local inference")
class LocalDecisions(unittest.IsolatedAsyncioTestCase):
    async def test_mlx_decisions(self) -> None:
        questions = {
            "cancel": YesNoQuestion("Does the customer want to cancel without rebooking?"),
            "intent": ChoiceQuestion("What action?", {"cancel": "Cancel", "move": "Reschedule"}),
            "urgency": ScoreQuestion("How urgent?", ("No rush", "Normal", "Immediate")),
        }
        async with MLXClassifier(
            os.environ["CLASSIFIER_MODEL"], os.environ["CLASSIFIER_PYTHON"]
        ) as classifier:
            await classifier.start()
            urgent = await classifier.classify(
                {"message": "Please cancel my appointment immediately. This is urgent."}, questions
            )
            later = await classifier.classify(
                {"message": "Please reschedule my appointment for next month. No rush."}, questions
            )

        self.assertGreater(urgent.yes("cancel"), 0.5)
        self.assertEqual(urgent.choice("intent"), "cancel")
        self.assertGreater(urgent.score("urgency"), 1)
        self.assertLess(later.yes("cancel"), 0.5)
        self.assertEqual(later.choice("intent"), "move")
        self.assertLess(later.score("urgency"), 1)
