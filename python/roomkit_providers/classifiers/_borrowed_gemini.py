"""Adapt a caller-owned gemini client without taking over its lifetime."""

from __future__ import annotations

import asyncio
import json
from collections.abc import Iterator, Mapping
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

DEVELOPER_API_VERSION = "v1beta"

_ERROR_TYPE_STATUS: dict[str, int] = {
    "invalid_request_error": 400,
    "authentication_error": 401,
    "permission_error": 403,
    "not_found_error": 404,
    "request_too_large": 413,
    "rate_limit_error": 429,
    "rate_limit_exceeded": 429,
    "api_error": 500,
    "server_error": 500,
    "internal_error": 500,
    "service_unavailable": 503,
    "timeout_error": 504,
    "overloaded_error": 529,
    # google.rpc codes, as a Google error body names them in ``status``.
    "INVALID_ARGUMENT": 400,
    "UNAUTHENTICATED": 401,
    "PERMISSION_DENIED": 403,
    "NOT_FOUND": 404,
    "RESOURCE_EXHAUSTED": 429,
    "INTERNAL": 500,
    "UNAVAILABLE": 503,
    "DEADLINE_EXCEEDED": 504,
}


def _status_in(value: Any) -> int | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, str) and value.isdigit():
        value = int(value)
    if isinstance(value, int) and 400 <= value <= 599:
        return value
    if isinstance(value, str):
        return _ERROR_TYPE_STATUS.get(value)
    return None


def _error_objects(body: Any, depth: int = 3) -> Iterator[dict[str, Any]]:
    if depth == 0 or not isinstance(body, dict):
        return
    for key in ("error", "data"):
        yield from _error_objects(body.get(key), depth - 1)
    yield body


def _described_status(body: Any) -> int | None:
    if isinstance(body, str):
        try:
            body = json.loads(body)
        except ValueError:
            return None
    for item in _error_objects(body):
        for key in ("code", "type", "status"):
            status = _status_in(item.get(key))
            if status is not None:
                return status
    return None


def server_status(exc: BaseException) -> int | None:
    carried = _status_in(getattr(exc, "status_code", None))
    if carried is not None:
        return carried
    described = _described_status(getattr(exc, "body", None))
    if described is not None:
        return described
    code = getattr(exc, "code", None)
    return code if isinstance(code, int) and _status_in(code) is not None else None


def _require_decisions() -> None:
    """google-genai with its Decisions API (3.2 or later), or a clear error
    naming the extra."""
    try:
        import google.genai.decisions  # noqa: F401 - the 3.2 resource's types
    except ImportError as exc:
        raise ImportError(
            "google-genai 3.2 or later is required for GeminiClassifier. "
            "Install it with: pip install roomkit[gemini]"
        ) from exc


class GeminiClassifier(Classifier):
    def __init__(self, client: Any, model: str, timeout: float) -> None:
        _require_decisions()
        self._client = client
        self._model = model
        self._timeout = timeout

    async def classify(self, state: State, questions: Mapping[str, Question]) -> Answers:
        call = self._client.aio.decisions.create(
            model=self._model,
            input=state if isinstance(state, str) else json.dumps(state, ensure_ascii=False),
            questions={name: _question(question) for name, question in questions.items()},
            api_version=DEVELOPER_API_VERSION,
        )
        try:
            response = await asyncio.wait_for(call, self._timeout)
        except TimeoutError as exc:
            raise ClassifierError(f"no answer within {self._timeout} s") from exc
        except Exception as exc:
            # The SDK's error classes for this resource are private: whatever
            # the call raised is reported with the status the server gave.
            raise ClassifierError(_failure(exc)) from exc
        return check_answers(questions, _answers(questions, response))


def _failure(exc: Exception) -> str:
    """What a failed call says: the HTTP status the server gave and its
    message, or the failure's type when no server answered."""
    status = server_status(exc)
    if status is not None:
        return f"the Decisions API answered HTTP {status}: {_server_message(exc)}"
    return f"the Decisions API call failed: {type(exc).__name__}: {exc}"


def _server_message(exc: Exception) -> str:
    """The message in the API's error body (``{"error": {"message": ...}}``),
    else what the exception says."""
    body = getattr(exc, "body", None)
    error = body.get("error") if isinstance(body, dict) else None
    message = error.get("message") if isinstance(error, dict) else None
    return message if isinstance(message, str) and message else str(exc)


def _question(question: Question) -> dict[str, Any]:
    if isinstance(question, ChoiceQuestion):
        return {
            "type": "choice",
            "instructions": question.instructions,
            "criteria": dict(question.options),
        }
    if isinstance(question, ScoreQuestion):
        return {
            "type": "score",
            "instructions": question.instructions,
            "criteria": list(question.levels),
        }
    return _noul(question)


def _noul(question: YesNoQuestion) -> dict[str, Any]:
    """A yes/no question, with what a yes and a no cover when the caller said."""
    asked: dict[str, Any] = {"type": "noul", "instructions": question.instructions}
    described = {"true_description": question.yes, "false_description": question.no}
    criteria = {side: text for side, text in described.items() if text is not None}
    if criteria:
        asked["criteria"] = criteria
    return asked


def _answers(questions: Mapping[str, Question], response: Any) -> Answers:
    """The answers *response* holds for *questions*, by name; an input the
    API's filters blocked fails the call, and ``check_answers`` refuses a
    question left without an answer of its type."""
    blocked = _block_reason(response)
    if blocked is not None:
        raise ClassifierError(f"the Decisions API blocked the input: {blocked}")
    held = getattr(response, "answers", None) or {}
    answers = Answers()
    for name, question in questions.items():
        answer = held.get(name)
        if _fits(question, answer):
            answers[name] = _answer(question, answer)
    return answers


def _block_reason(response: Any) -> str | None:
    """Why the API's input filters blocked the call, when they did."""
    feedback = getattr(response, "prompt_feedback", None)
    reason = getattr(feedback, "block_reason", None)
    if reason is None:
        return None
    message = getattr(feedback, "block_reason_message", None)
    return f"{reason} ({message})" if message else str(reason)


def _fits(question: Question, answer: Any) -> bool:
    """Whether *answer* is of its question's type, and a choice one of the
    options asked."""
    kind = getattr(answer, "type", None)
    if isinstance(question, ChoiceQuestion):
        return kind == "choice" and getattr(answer, "choice", None) in question.options
    if isinstance(question, ScoreQuestion):
        return kind == "score"
    return kind == "noul"


def _answer(question: Question, answer: Any) -> Answer:
    try:
        # float() refuses a None: the SDK hands back unvalidated a body that
        # fails its own validation.
        if isinstance(question, ChoiceQuestion):
            spread = {str(option): float(p) for option, p in answer.probabilities.items()}
            return ChoiceAnswer(str(answer.choice), spread)
        if isinstance(question, ScoreQuestion):
            by_level = {int(level): float(p) for level, p in answer.probabilities.items()}
            levels = tuple(by_level.get(i, 0.0) for i in range(len(question.levels)))
            return ScoreAnswer(float(answer.score), levels)
        return YesNoAnswer(float(answer.noul))
    except (AttributeError, TypeError, ValueError) as exc:
        raise ClassifierError(f"an answer the Decisions API gave cannot be read: {exc}") from exc
