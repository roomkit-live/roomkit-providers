"""Adapt a caller-owned typesafe client without taking over its lifetime."""

from __future__ import annotations

import asyncio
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
    check_answers,
)


def _import_sdk(jev: bool) -> Any:
    """The TypeSafe SDK, or a clear error naming the extra."""
    try:
        import typesafe_sdk

        return typesafe_sdk
    except ImportError as exc:
        owner = "JevClassifier" if jev else "SystemOneClassifier"
        raise ImportError(
            f"typesafe-sdk is required for {owner}. Install it with: pip install roomkit[typesafe]"
        ) from exc


class _Borrowed(Classifier):
    def __init__(
        self, client: Any, model: str | None, timeout: float, *, jev: bool = False
    ) -> None:
        self._jev = jev
        self._sdk = _import_sdk(jev)
        self._client = client
        self._model = model
        self._timeout = timeout

    async def classify(self, state: State, questions: Mapping[str, Question]) -> Answers:
        asked = {name: self._question(question) for name, question in questions.items()}
        options = {"model": self._model} if self._model else {}
        try:
            call = self._client.system_one(state, asked, **options)
            response = await asyncio.wait_for(call, self._timeout)
        except TimeoutError as exc:
            raise ClassifierError(f"no answer within {self._timeout} s") from exc
        except self._sdk.TypeSafeError as exc:
            raise ClassifierError(str(exc)) from exc
        answers = Answers()
        for name, question in questions.items():
            answer = response.answers.get(name)
            if answer is not None and (self._jev or _fits(question, answer)):
                answers[name] = _answer(question, answer, self._jev)
        return check_answers(questions, answers)

    def _question(self, question: Question) -> Any:
        sdk = self._sdk
        if isinstance(question, ChoiceQuestion):
            return sdk.Choice(instructions=question.instructions, criteria=dict(question.options))
        if isinstance(question, ScoreQuestion):
            return sdk.Score(instructions=question.instructions, criteria=list(question.levels))
        described = {"true": question.yes, "false": question.no}
        criteria = {k: v for k, v in described.items() if v is not None} or None
        return sdk.Noul(instructions=question.instructions, criteria=criteria)


def _fits(question: Question, answer: Any) -> bool:
    """Whether a server's answer is of its question's type, and a choice one
    of the options asked; ``check_answers`` refuses a question left without."""
    kind = getattr(answer, "type", None)
    if isinstance(question, ChoiceQuestion):
        return kind == "choice" and answer.choice in question.options
    if isinstance(question, ScoreQuestion):
        return kind == "score"
    return kind == "noul"


def _answer(question: Question, answer: Any, jev: bool) -> Answer:
    if isinstance(question, ChoiceQuestion):
        return ChoiceAnswer(answer.choice, dict(answer.probabilities))
    if isinstance(question, ScoreQuestion):
        levels = tuple(answer.probabilities.get(i, 0.0) for i in range(len(question.levels)))
        score = answer.score if jev else _expected_level(levels, answer.score)
        return ScoreAnswer(score, levels)
    return YesNoAnswer(answer.noul)


def _expected_level(levels: tuple[float, ...], sent: float) -> float:
    """The probability-weighted level, the score RFC §6.8 defines; the server's
    own when it sent no probabilities to weigh."""
    total = sum(levels)
    if total <= 0:
        return sent
    return sum(index * p for index, p in enumerate(levels)) / total


class JevClassifier(_Borrowed):
    def __init__(self, client: Any, model: str | None, timeout: float) -> None:
        super().__init__(client, model, timeout, jev=True)


class SystemOneClassifier(_Borrowed):
    """Check the type of each answer and normalize score probabilities."""
