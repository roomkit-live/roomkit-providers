"""Adapt a caller-owned openai client without taking over its lifetime."""

from __future__ import annotations

import asyncio
import json
from collections.abc import Mapping
from typing import Any

from roomkit.classifiers import (
    Answer,
    Answers,
    ChoiceAnswer,
    ChoiceQuestion,
    Classifier,
    ClassifierError,
    Question,
    ScoreAnswer,
    ScoreQuestion,
    State,
    YesNoAnswer,
    YesNoQuestion,
    check_answers,
)


def import_openai(owner: str, extra: str) -> Any:
    try:
        import openai
    except ImportError as exc:
        raise ImportError(
            f"openai is required for {owner}. Install it with: pip install roomkit[{extra}]"
        ) from exc
    version = getattr(openai, "__version__", None)
    major = version.partition(".")[0] if isinstance(version, str) else ""
    if major.isdigit() and int(major) < 3:
        raise ImportError(
            f"openai {version} is installed, and {owner} needs openai 3 or later. "
            f"Upgrade it with: pip install 'roomkit[{extra}]'"
        )
    return openai


def status_error_text(exc: BaseException) -> str:
    response: Any = getattr(exc, "response", None)
    try:
        text = response.text.strip()
    except (AttributeError, RuntimeError):
        return str(exc)
    if not text:
        return str(exc)
    try:
        body = json.loads(text)
    except ValueError:
        return text
    return f"Error code: {response.status_code} - {body}"


class OpenAIClassifier(Classifier):
    def __init__(self, client: Any, model: str, timeout: float) -> None:
        self._sdk = import_openai("OpenAIClassifier", "openai")
        self._client = client
        self._model = model
        self._timeout = timeout

    async def classify(self, state: State, questions: Mapping[str, Question]) -> Answers:
        body = {
            "model": self._model,
            "input": state if isinstance(state, str) else json.dumps(state, ensure_ascii=False),
            "questions": [_question(name, question) for name, question in questions.items()],
        }
        try:
            payload = await asyncio.wait_for(
                self._client.post("/decisions", body=body, cast_to=object), self._timeout
            )
        except TimeoutError as exc:
            raise ClassifierError(f"no answer within {self._timeout} s") from exc
        except self._sdk.APIStatusError as exc:
            # The whole body the API answered with, on every SDK release.
            raise ClassifierError(status_error_text(exc)) from exc
        except self._sdk.OpenAIError as exc:
            raise ClassifierError(str(exc)) from exc
        return check_answers(questions, _answers(questions, payload))


def _question(name: str, question: Question) -> dict[str, Any]:
    if isinstance(question, ChoiceQuestion):
        return {
            "type": "choice",
            "name": name,
            "instructions": question.instructions,
            "choices": [
                {"value": option, "description": described}
                for option, described in question.options.items()
            ],
        }
    if isinstance(question, ScoreQuestion):
        return {
            "type": "score",
            "name": name,
            "instructions": question.instructions,
            "levels": [{"label": level} for level in question.levels],
        }
    return {"type": "predicate", "name": name, "instructions": _predicate(question)}


def _predicate(question: YesNoQuestion) -> str:
    """A yes/no question as a predicate: the API takes instructions alone, so
    what a yes and a no cover joins them."""
    covered = [
        f"{side}: {text}" for side, text in (("Yes", question.yes), ("No", question.no)) if text
    ]
    return " ".join([question.instructions, *covered])


def _answers(questions: Mapping[str, Question], payload: Any) -> Answers:
    """The answers *payload* holds for *questions*, by name; a question the
    API declined fails the call."""
    if not isinstance(payload, dict) or not isinstance(payload.get("answers"), list):
        raise ClassifierError("the Decisions API answered without answers")
    answers = Answers()
    for answer in payload["answers"]:
        if not isinstance(answer, dict):
            raise ClassifierError("the Decisions API answered something it cannot read")
        name = answer.get("name")
        if answer.get("type") == "refusal":
            raise ClassifierError(f"the Decisions API declined to answer {name!r}")
        question = questions.get(name) if isinstance(name, str) else None
        if question is not None:
            answers[name] = _answer(question, answer)
    return answers


def _answer(question: Question, answer: dict[str, Any]) -> Answer:
    try:
        if isinstance(question, ChoiceQuestion):
            spread = {str(p["value"]): float(p["probability"]) for p in answer["probabilities"]}
            return ChoiceAnswer(str(answer["choice"]), spread)
        if isinstance(question, ScoreQuestion):
            by_level = {int(p["value"]): float(p["probability"]) for p in answer["probabilities"]}
            levels = range(len(question.levels))
            return ScoreAnswer(float(answer["score"]), tuple(by_level.get(i, 0.0) for i in levels))
        return YesNoAnswer(float(answer["probability"]))
    except (KeyError, TypeError, ValueError) as exc:
        raise ClassifierError(f"an answer the Decisions API gave cannot be read: {exc}") from exc
