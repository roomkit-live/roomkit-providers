"""The parts of aic-sdk 4.x the denoiser uses, without a license or a model.

A mock accepts any call: the denoiser once passed its tests against one while
every real SDK refused its first call. This fake has the SDK's signatures and
refuses what it refuses. ``test_aicoustics_sdk.py`` compares the two.
"""

from __future__ import annotations

import enum
from collections.abc import Callable
from types import SimpleNamespace
from typing import Any

import numpy as np

Samples = np.ndarray[Any, Any]


class EnhancerParameter(enum.Enum):
    Bypass = 0
    EnhancementLevel = 1
    VoiceGain = 2


class Model:
    @staticmethod
    def download(model_id: str, download_dir: str) -> str:
        return f"{download_dir}/{model_id}.aicmodel"

    @staticmethod
    def from_file(path: str) -> Model:
        if not isinstance(path, str):
            raise TypeError("path must be a string")
        return Model()


class AudioConfig:
    def __init__(
        self, sample_rate: int, block_size: int, variable_block_size: bool = False
    ) -> None:
        self.sample_rate = sample_rate
        self.block_size = block_size
        self.variable_block_size = variable_block_size

    @staticmethod
    def optimal(
        model: Model,
        sample_rate: int | None = None,
        block_size: int | None = None,
        variable_block_size: bool = False,
    ) -> AudioConfig:
        if not isinstance(model, Model):
            raise TypeError("model must be a loaded Model")
        rate = sample_rate or 16000
        return AudioConfig(rate, block_size or rate // 100, variable_block_size)


class EnhancerContext:
    def __init__(self) -> None:
        self.parameters: dict[EnhancerParameter, float] = {}

    def set_parameter(self, parameter: EnhancerParameter, value: float) -> None:
        if not isinstance(parameter, EnhancerParameter):
            raise TypeError("parameter must be an EnhancerParameter")
        self.parameters[parameter] = value


class Enhancer:
    def __init__(
        self,
        model: Model,
        license_key: str,
        config: AudioConfig | None = None,
        otel_config: object = None,
    ) -> None:
        if not isinstance(model, Model):
            raise TypeError("model must be a loaded Model")
        self.license_key = license_key
        self.config = config
        self.context = EnhancerContext()
        self.blocks: list[Samples] = []

    def get_context(self) -> EnhancerContext:
        return self.context

    def process(self, audio: Samples) -> Samples:
        if self.config is None:
            raise RuntimeError("the enhancer is not initialized")
        if audio.dtype != np.float32 or audio.shape != (self.config.block_size,):
            raise ValueError(f"expected one mono float32 block, got {audio.dtype} {audio.shape}")
        self.blocks.append(audio.copy())
        return self.enhance(audio)

    def enhance(self, audio: Samples) -> Samples:
        return np.zeros_like(audio)


def fake_sdk(enhance: Callable[[Samples], Samples] = np.zeros_like) -> SimpleNamespace:
    """The module as the denoiser imports it, with what it created and loaded."""
    enhancers: list[Enhancer] = []
    downloads: list[tuple[str, str]] = []

    class RecordedModel(Model):
        @staticmethod
        def download(model_id: str, download_dir: str) -> str:
            downloads.append((model_id, download_dir))
            return Model.download(model_id, download_dir)

    class RecordedEnhancer(Enhancer):
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            super().__init__(*args, **kwargs)
            enhancers.append(self)

        def enhance(self, audio: Samples) -> Samples:
            return enhance(audio)

    return SimpleNamespace(
        Model=RecordedModel,
        AudioConfig=AudioConfig,
        Enhancer=RecordedEnhancer,
        EnhancerParameter=EnhancerParameter,
        enhancers=enhancers,
        downloads=downloads,
    )
