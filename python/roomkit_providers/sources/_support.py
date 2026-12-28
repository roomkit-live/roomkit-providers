"""Source rate limits and URL logging for both inbound protocols."""

from __future__ import annotations

import time
from urllib.parse import urlsplit, urlunsplit

from roomkit.models import RateLimit


def safe_url(url: str) -> str:
    """Keep the endpoint path and exclude credentials from the source name."""
    try:
        parts = urlsplit(url)
        port = parts.port
    except ValueError:
        return "<unparseable-url>"
    if not parts.scheme and not parts.netloc:
        return url
    host = parts.hostname or ""
    if port is not None:
        host = f"{host}:{port}"
    if parts.username:
        host = f"<redacted>@{host}"
    cleaned = urlunsplit((parts.scheme, host, parts.path, "", ""))
    return f"{cleaned}?<redacted>" if parts.query else cleaned


class TokenBucketRateLimiter:
    """Per-channel token bucket rate limiter.

    Uses ``RateLimit.max_per_second`` for the bucket refill rate.
    Falls back to ``max_per_minute / 60`` or ``max_per_hour / 3600``.

    Call acquire on the same event loop. It updates the bucket without yielding.
    """

    def __init__(self, burst_seconds: float = 1.0) -> None:
        # channel_id -> (tokens, last_refill_time)
        self._buckets: dict[str, tuple[float, float]] = {}
        self._burst_seconds = burst_seconds

    def _rate_per_second(self, rate_limit: RateLimit) -> float:
        if rate_limit.max_per_second is not None:
            return rate_limit.max_per_second
        if rate_limit.max_per_minute is not None:
            return rate_limit.max_per_minute / 60.0
        if rate_limit.max_per_hour is not None:
            return rate_limit.max_per_hour / 3600.0
        return float("inf")

    def _refill(self, channel_id: str, rate: float) -> float:
        """Refill tokens and return current count."""
        now = time.monotonic()
        # Even a slow channel must accumulate enough credit for one delivery.
        max_tokens = max(1.0, rate * self._burst_seconds)
        tokens, last_refill = self._buckets.get(channel_id, (max_tokens, now))
        elapsed = now - last_refill
        tokens = min(tokens + elapsed * rate, max_tokens)
        self._buckets[channel_id] = (tokens, now)
        return tokens

    def acquire(self, channel_id: str, rate_limit: RateLimit) -> bool:
        """Try to acquire a token. Returns True if allowed, False if rate limited."""
        rate = self._rate_per_second(rate_limit)
        if rate == float("inf"):
            return True

        tokens = self._refill(channel_id, rate)
        if tokens >= 1.0:
            self._buckets[channel_id] = (tokens - 1.0, time.monotonic())
            return True
        return False
