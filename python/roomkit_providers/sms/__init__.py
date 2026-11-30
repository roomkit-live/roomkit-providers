"""The SMS providers (RFC Appendix A.1), one module per vendor.

Each is a RoomKit ``SMSProvider``: it is given to RoomKit's ``SMSChannel``
as RoomKit's own is. A vendor's module holds its class and its
configuration, under the vendor's own name, and the readers of its
webhook, as RoomKit's functions of the same names read one.

What every SMS provider here shares is written once, in this package: a
send crosses to the contract the Rust providers implement, and what they
answer comes back as RoomKit's ``ProviderResult``, the time the send's
request took written on the telemetry the channel hands the provider.

``extract_sms_meta`` reads a webhook by its vendor's name, as RoomKit's
function of the same name does.
"""

from __future__ import annotations

import json
from typing import Any

from roomkit.providers.sms import WebhookMeta

from .. import _native, _process
from ._provider import _webhook_meta_of

__all__ = ["extract_sms_meta"]


def extract_sms_meta(provider: str, payload: dict[str, Any]) -> WebhookMeta:
    """What a webhook of the SMS vendor ``provider`` says, normalized as
    RoomKit's ``WebhookMeta``: the vendor named in any case, as RoomKit's
    function reads it.

    Raises:
        ValueError: If no SMS provider of the package has that name.
    """
    vendors = _native.sms_vendors()
    name = provider.lower()
    if name not in vendors:
        supported = ", ".join(sorted(vendors))
        raise ValueError(f"Unknown SMS provider: {provider}. Supported: {supported}")
    _process.start()
    return _webhook_meta_of(_native.sms_webhook_meta(name, json.dumps(payload)))
