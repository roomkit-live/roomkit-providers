"""Hold the fake SDK of the denoiser tests to the installed aic-sdk."""

from __future__ import annotations

import inspect

import fake_aic_sdk as fake
import pytest

aic_sdk = pytest.importorskip("aic_sdk")


@pytest.mark.parametrize(
    "path",
    [
        "AudioConfig",
        "AudioConfig.optimal",
        "Enhancer",
        "Enhancer.get_context",
        "Enhancer.process",
        "EnhancerContext.set_parameter",
        "Model.download",
        "Model.from_file",
    ],
)
def test_the_fake_has_the_signature_of_the_sdk(path: str) -> None:
    assert parameters(fake, path) == parameters(aic_sdk, path)


def test_the_fake_has_the_parameters_of_the_sdk() -> None:
    names = {name for name in dir(aic_sdk.EnhancerParameter) if not name.startswith("_")}
    assert set(fake.EnhancerParameter.__members__) == names


def test_the_sdk_describes_a_block_as_the_fake_does() -> None:
    config = aic_sdk.AudioConfig(16000, 240)
    assert (config.sample_rate, config.block_size) == (16000, 240)


def parameters(module: object, path: str) -> list[tuple[str, bool]]:
    """Each argument's name, and whether a call can leave it out."""
    found = module
    for name in path.split("."):
        found = getattr(found, name)
    assert callable(found)
    return [
        (name, parameter.default is not inspect.Parameter.empty)
        for name, parameter in inspect.signature(found).parameters.items()
    ]
