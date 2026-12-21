"""Translate RoomKit questions and answers once for every native classifier."""

from __future__ import annotations

import json
from collections.abc import Mapping
from importlib import import_module
from pathlib import Path
from typing import Any, ClassVar, Self

from pydantic import BaseModel, SecretStr
from roomkit.classifiers import (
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

from .. import _native, _process
from ..llm._failure import ProviderFailure
from ._config import Config


def _question(question: Question) -> dict[str, Any]:
    match question:
        case YesNoQuestion(instructions, yes, no):
            return {"instructions": instructions, "yes": yes, "no": no}
        case ChoiceQuestion(instructions, options):
            return {"instructions": instructions, "options": dict(options)}
        case ScoreQuestion(instructions, levels):
            return {"instructions": instructions, "levels": levels}
        case _:
            raise ClassifierError("unknown question type")


def _answers(raw: str, questions: Mapping[str, Question]) -> Answers:
    answers = Answers()
    for name, value in json.loads(raw).items():
        if "probability" in value:
            answers[name] = YesNoAnswer(value["probability"])
        elif "choice" in value:
            answers[name] = ChoiceAnswer(value["choice"], value["probabilities"])
        else:
            answers[name] = ScoreAnswer(value["score"], tuple(value["probabilities"]))
    return check_answers(questions, answers)


class _Bridge:
    _config: ClassVar[type[Config]]
    _native_classifier: _native._Classifier
    _borrowed: Classifier | None = None

    def _build(
        self, config: BaseModel, key: str | SecretStr | None, timeout: float, client: Any = None
    ) -> None:
        _process.enter()
        if client is not None:
            # An explicitly supplied Python SDK client stays in its host event loop.
            adapter = getattr(self._config, "adapter", None)
            if adapter is None:
                raise TypeError("this classifier manages its own client")
            module, _, name = adapter.rpartition(".")
            constructor = getattr(import_module(f".{module}", __package__), name)
            self._borrowed = constructor(
                client=client, model=config.model_dump().get("model"), timeout=timeout
            )
            return
        _process.start()
        self._native_classifier = _native._Classifier(
            self._config._vendor, config.model_dump_json(), key, timeout
        )

    async def _decide(
        self, state: State, questions: Mapping[str, Question], *, content: bool
    ) -> Answers:
        _process.enter()
        if self._borrowed is not None:
            if content:
                raise ClassifierError("native content requires a native classifier client")
            return await self._borrowed.classify(state, questions)
        asked = dict(questions)
        try:
            raw = await self._native_classifier.classify(
                json.dumps(dict(state) if isinstance(state, Mapping) else state, allow_nan=False),
                json.dumps({name: _question(q) for name, q in asked.items()}, allow_nan=False),
                content,
            )
        except ProviderFailure as exc:
            raise ClassifierError(str(exc)) from exc
        except (ValueError, TypeError) as exc:
            raise ClassifierError("decision input must be JSON-compatible") from exc
        return _answers(raw, asked)


class Provider[C: Config](_Bridge, Classifier):
    """Ask all questions in a single decision request."""

    def __init_subclass__(cls, *, config: type[Config]) -> None:
        super().__init_subclass__()
        cls._config = config

    def __init__(
        self,
        api_key: str | SecretStr | None = None,
        *,
        model: str | None = None,
        timeout: float = 3.0,
        client: Any | None = None,
    ) -> None:
        config = self._config() if model is None else self._config(model=model)
        self._build(config, api_key, timeout, client)

    async def __aenter__(self) -> Self:
        _process.enter()
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.close()

    async def classify(self, state: State, questions: Mapping[str, Question]) -> Answers:
        return await self._decide(state, questions, content=False)

    async def close(self) -> None:
        _process.enter()
        if self._borrowed is not None:
            await self._borrowed.close()
            return
        try:
            await self._native_classifier.close()
        except ProviderFailure as exc:
            raise ClassifierError(str(exc)) from exc


class Multimodal(_Bridge):
    """Keep native content distinct from a JSON list used as ordinary state."""

    async def classify_content(
        self, content: list[Any], questions: Mapping[str, Question]
    ) -> Answers:
        return await self._decide(content, questions, content=True)


class Endpoint(_Bridge):
    """Use the server and optional credential chosen by the caller."""

    def __init__(
        self,
        base_url: str | None = None,
        *,
        model: str | None = None,
        api_key: str | SecretStr | None = None,
        timeout: float = 10.0,
        client: Any | None = None,
    ) -> None:
        self._build(self._config(base_url=base_url, model=model), api_key, timeout, client)


class ManagedServer(_Bridge):
    """Load the configured model on demand or explicitly with start()."""

    def __init__(self, config: BaseModel, *, timeout: float = 30.0) -> None:
        if not (isinstance(config, Config) and config._vendor == self._config._vendor) and not (
            self._config._accepts_sdk(config, subclasses=True)
        ):
            raise TypeError("expected the managed server configuration")
        self._build(config, None, timeout)

    async def start(self) -> None:
        _process.enter()
        try:
            await self._native_classifier.start()
        except ProviderFailure as exc:
            raise ClassifierError(str(exc)) from exc


class LocalModel(ManagedServer):
    """Run a local checkpoint with the selected Python interpreter."""

    def __init__(
        self, model_dir: str | Path, python_executable: str | Path, *, timeout: float = 60.0
    ) -> None:
        config = self._config(model_dir=str(model_dir), python_executable=str(python_executable))
        self._build(config, None, timeout)
