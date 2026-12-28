"""File handling for video and room recordings. Shared SDK rules are checked in tests."""

from __future__ import annotations

import contextlib
import logging
import pathlib
import re
from datetime import UTC, datetime
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from roomkit.video import VideoRecordingConfig, VideoSession
    from roomkit.voice.pipeline.recorder import RecordingEncryption

logger = logging.getLogger(__name__)


def safe_filename(value: str) -> str:
    """Sanitize a string for use in filenames."""
    return re.sub(r"[^\w\-]", "_", value)


_URL_SCHEME = re.compile(r"^[A-Za-z][A-Za-z0-9+.\-]*://")
"""A URL's scheme and authority marker (``s3://``, ``gcs://``, ``file://``)."""

_PLAIN_FORMAT = re.compile(r"[A-Za-z0-9]+")
"""A container format a recording's file can be named with: a plain extension."""


def validate_recording_format(fmt: str) -> str:
    """Validate the format a recording's file is named with, and return it.

    The format becomes the file's extension, so one that is no plain extension
    (``mp4/../../x``) names a file outside the storage directory, which RFC
    §12.11 forbids: POSIX refuses to open it, Windows resolves it there. It is
    refused rather than sanitized, as a storage containing '..' is, and before
    the storage directory is created.
    """
    if not _PLAIN_FORMAT.fullmatch(fmt):
        raise ValueError(f"Recording format must be a plain file extension: {fmt!r}")
    return fmt


def validate_storage_path(storage: str) -> str:
    """Validate and resolve a storage directory path.

    Rejects a URL (``s3://bucket``): the recorders write to a local directory,
    and a URL would be read as a relative path, the recording landing in the
    clear on local disk under ``./s3:/bucket`` while the caller meant an object
    store (RFC §12.3.7, §12.11). Rejects paths containing '..' components to
    prevent traversal. Creates the directory if it doesn't exist. Returns the
    resolved path.
    """
    if _URL_SCHEME.match(storage):
        raise ValueError(f"Storage must be a directory, not a URL: {storage}")
    if ".." in pathlib.PurePath(storage).parts:
        raise ValueError(f"Storage path must not contain '..': {storage}")
    resolved = str(pathlib.Path(storage).resolve())
    Path(resolved).mkdir(parents=True, exist_ok=True)
    return resolved


def encrypt_finished_recording(encryption: RecordingEncryption, path: str) -> str | None:
    """Encrypt one finished recording at rest, or delete it (RFC §17.6).

    The one place every file recorder hands a finished file to the cipher.
    Returns the encrypted artifact's path, or ``None`` when the cipher failed:
    the plaintext is then deleted rather than left in the clear, because a
    caller that asked for encryption at rest must not be handed a plaintext
    recording on account of a missing key.
    """
    try:
        return encryption.encrypt_file(path)
    except Exception:
        logger.exception("Recording encryption failed for %s — discarding the plaintext file", path)
        with contextlib.suppress(OSError):
            Path(path).unlink()
        return None


def build_recording_path(
    session: VideoSession,
    config: VideoRecordingConfig,
    *,
    recording_id: str,
    fmt: str,
) -> str:
    """Build and validate the output file path for a recording.

    Returns the full resolved path to the recording file.
    """
    safe_id = safe_filename(session.id[:16])
    ts = datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    storage = config.storage or str(Path.cwd() / "recordings")
    resolved = validate_storage_path(storage)
    return str(Path(resolved) / f"{safe_id}_{ts}_{recording_id}.{fmt}")


def store_finished_recording(
    config: VideoRecordingConfig, path: str
) -> tuple[str, int, dict[str, object]]:
    """Store a finished recording file at rest as configured (RFC §17.6).

    Returns the stored file's path, its size and the result metadata. With
    ``encryption`` the file goes through the cipher: the path is the
    encrypted artifact's, and ``metadata["encryption"]`` the cipher's name. A
    file the cipher could not encrypt is deleted, and no path is returned.
    With ``storage_encrypted_at_rest`` and no ``encryption``, the file stays
    as written and the metadata says ``"storage"``. With neither, it stays as
    written, in the clear, and the metadata claims nothing. A file never created is reported
    at its path, with size 0.
    """
    if not Path(path).exists():
        return path, 0, {}
    if config.encryption is None:
        claim: dict[str, object] = (
            {"encryption": "storage"} if config.storage_encrypted_at_rest else {}
        )
        return path, Path(path).stat().st_size, claim
    stored = encrypt_finished_recording(config.encryption, path)
    if stored is None:
        return "", 0, {}
    size = Path(stored).stat().st_size if Path(stored).exists() else 0
    return stored, size, {"encryption": config.encryption.name}
