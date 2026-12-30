"""Legacy PolarGrid lookups backed by the native model and edge catalogue."""

from __future__ import annotations

import json

from roomkit.providers.ai import ModelInfo

from roomkit_providers.llm.polargrid import PolarGrid

_catalogue = json.loads(PolarGrid._catalogue_details())
REGION_ALIASES: dict[str, str] = _catalogue["aliases"]
_REGION_IDS = tuple(edge.id for edge in PolarGrid.available_regions() if edge.id)
MODELS = PolarGrid.available_models()
CURATED_BY_ID = {model["id"]: ModelInfo.model_validate(model) for model in _catalogue["curated"]}
VOICE_MODELS = [
    model
    for model in CURATED_BY_ID.values()
    if {"speech", "transcription"}.intersection(model.capabilities)
]
MODELS_BY_ID = {key: model for key, model in CURATED_BY_ID.items() if model not in VOICE_MODELS}
_PUBLIC_IDS = {model.id for model in MODELS}
PILOT_MODELS = [model for model in MODELS_BY_ID.values() if model.id not in _PUBLIC_IDS]
del _catalogue


def resolve_region_id(region: str) -> str | None:
    """Return the canonical edge ID for an ID or alias."""
    normalized = region.lower()
    resolved = REGION_ALIASES.get(normalized, normalized)
    return resolved if resolved in _REGION_IDS else None


def region_choices() -> str:
    """List accepted edge IDs and aliases for configuration errors."""
    ids = ", ".join(_REGION_IDS)
    aliases = ", ".join(sorted(REGION_ALIASES))
    return f"ids ({ids}) or aliases ({aliases})"
