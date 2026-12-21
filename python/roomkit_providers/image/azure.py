"""Azure OpenAI generation and editing through a named deployment."""

from __future__ import annotations

from typing import TYPE_CHECKING

from pydantic import SecretStr

from ._config import Config
from ._provider import HttpImageProvider

__all__ = ["AzureImage", "AzureImageConfig"]


class AzureImageConfig(
    Config,
    vendor="azure",
    stands_for="roomkit.providers.azure.AzureImageConfig",
    rewritten=("azure_endpoint",),
    urls=("azure_endpoint",),
):
    """Use the resource key and endpoint, with the deployment name as model."""

    api_key: SecretStr
    azure_endpoint: str
    api_version: str = "2025-04-01-preview"
    model: str
    quality: str | None = None
    background: str | None = None
    output_format: str | None = None
    timeout: float = 120.0
    connect_timeout: float = 5.0


if TYPE_CHECKING:
    from roomkit.providers.azure import AzureImageConfig as RoomKitAzureImageConfig

    _Accepted = AzureImageConfig | RoomKitAzureImageConfig
else:
    _Accepted = AzureImageConfig


class AzureImage(HttpImageProvider[_Accepted], config=AzureImageConfig):
    """Generate or edit images on Azure. Paid requests are never retried automatically."""
