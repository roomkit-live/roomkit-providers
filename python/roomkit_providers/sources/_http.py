"""HTTP negotiation, timeouts and resumption headers for event streams."""

from __future__ import annotations

import httpx2

from roomkit_providers.realtime._url_refusal import masking_url_refusal

Event = httpx2.ServerSentEvent
Client = httpx2.AsyncClient


def accept(response: httpx2.Response) -> None:
    """Refuse an answer that is no event stream, as httpx2 does at the
    first read, but before the source calls itself connected: a refused
    answer is a failed attempt, never announced to the kit as a connection.

    A stream is read off a 200 alone, as a browser's EventSource does; the
    status is told first, so a 401 reads as one. The URL stays out of the
    message, which the source's health and the kit's ``source_error`` carry.
    """
    if response.status_code != 200:
        raise httpx2.SSEError(
            f"Expected response with status 200, got {response.status_code}.",
            request=response.request,
        )
    content_type = response.headers.get("content-type", "").partition(";")[0].strip()
    if content_type.lower() != "text/event-stream":
        raise httpx2.SSEError(
            f"Expected response with content type 'text/event-stream', got {content_type!r}.",
            request=response.request,
        )


def connection_client(timeout: float, connect_timeout: float) -> httpx2.AsyncClient:
    """The client for one connection. ``read=None`` keeps the stream open
    through idle periods between events; the connect is bounded on its
    own so a dead host is given up on in seconds, not after ``timeout``."""
    limits = httpx2.Timeout(timeout, connect=connect_timeout, read=None)
    return masking_url_refusal(lambda: httpx2.AsyncClient(timeout=limits))


def request_headers(initial: dict[str, str], last_event_id: str | None) -> httpx2.Headers:
    """The caller's headers, with Last-Event-ID for resumption. The
    stream is asked for events whatever the caller's headers say, as
    httpx-sse did; httpx2's own defaults yield to the caller's. Each
    header set here replaces the caller's of any case."""
    headers = httpx2.Headers(initial)
    headers["Accept"] = "text/event-stream"
    headers["Cache-Control"] = "no-store"
    if last_event_id:
        headers["Last-Event-ID"] = last_event_id
    return headers
