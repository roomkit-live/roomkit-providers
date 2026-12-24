"""French overlap policy. Keep the VAD and the decision to stop playback separate."""

from __future__ import annotations

import re

from roomkit.voice.pipeline.backchannel import (
    FRENCH_BACKCHANNELS,
    BackchannelContext,
    PhraseBackchannelDetector,
)

from ._duplex_alignment import spoken

_WORD = re.compile(r"\w+")
_BACKCHANNEL = PhraseBackchannelDetector(
    (*FRENCH_BACKCHANNELS, "ouï", "ouioui", "ouiouioui"), max_words=6
)
# These brief prompts are acknowledgements while the assistant is talking,
# but ask for a new response once the speaker has drained.
_RESUME = re.compile(r"\b(?:continue|continuez|vas[- ]y|allez[- ]y)\b", re.I)
_STOP = {"stop", "arrêt", "arrête", "arrêtes", "attends", "attend", "pause", "silence", "chut"}


def tokens(text: str) -> list[str]:
    return _WORD.findall(text.casefold())


def acknowledgement(text: str, *, final: bool = True) -> bool:
    decision = _BACKCHANNEL.classify(BackchannelContext(transcript=text, is_final=final))
    return decision.is_backchannel or decision.pending


def stop_only(text: str) -> bool:
    words = tokens(text)
    return bool(words) and all(w in _STOP for w in words)


def _echo(text: str, recent: list[str]) -> bool:
    """Recognize e.g. 'deux, trois, oui, oui' without throwing away a new request."""
    if not recent:
        return False
    words = spoken(text)
    # A single repeated word can be a genuine answer. Require a phrase or an
    # accompanying acknowledgement before treating it as speaker leakage.
    rest = [w for w in words if not acknowledgement(w)]
    if not rest or (len(rest) == 1 and len(words) == 1):
        return False
    reference = [w for w in recent if not acknowledgement(w)]
    return any(reference[i : i + len(rest)] == rest for i in range(len(reference) - len(rest) + 1))


def overlap_text(text: str, recent: list[str], *, final: bool, finished: bool = False) -> str:
    """Restrict the filter to overlapping speech. Commands have priority."""
    for match in _WORD.finditer(text):
        if match.group().casefold() in _STOP:
            before = re.sub(r"\bmais[\W_]*$", "", text[: match.start()], flags=re.I)
            if not tokens(before) or acknowledgement(before) or _echo(before, recent):
                return text[match.start() :]
            return text
    resume = finished and final and _RESUME.search(text)
    if (not resume and acknowledgement(text, final=final)) or _echo(text, recent):
        return ""
    return text


def explicit_stop(text: str) -> bool:
    words = tokens(text)
    return bool(words) and words[0] in _STOP


def give_floor(text: str, action: str, final: bool) -> bool:
    words = tokens(text)
    if not words or acknowledgement(text, final=final):
        return False
    if explicit_stop(text):
        return True
    if action == "CONTINUE":
        # A completed correction after a positive opening is still a new turn.
        return final and "mais" in words and words[-1] != "mais"
    return final or (action in {"YIELD", "STEER"} and len(words) >= 2)
