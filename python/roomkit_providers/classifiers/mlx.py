"""Local Nemotron 3.5 Decision inference on Apple silicon."""

from ._config import Config
from ._provider import LocalModel, Provider

__all__ = ["MLXClassifier"]


class _MLXConfig(Config, vendor="mlx"):
    model_dir: str
    python_executable: str


class MLXClassifier(LocalModel, Provider[_MLXConfig], config=_MLXConfig):
    """Load a local Nemotron Decision checkpoint in a dedicated MLX process."""
