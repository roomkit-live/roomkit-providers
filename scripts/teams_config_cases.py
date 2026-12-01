"""The configuration cases ``generate_teams_cases.py`` runs on RoomKit's
Python ``TeamsConfig``: what it keeps of its keyword arguments, as its JSON
form writes it, and what its validator refuses.
"""

from __future__ import annotations

from typing import Any

from wire_capture import Case, registrar

CASES: list[Case] = []
case = registrar(CASES)

PASSWORD = "<config secret>"
KEY = "-----BEGIN PRIVATE KEY-----\n<config key>\n-----END PRIVATE KEY-----"
CERTIFICATE = "-----BEGIN CERTIFICATE-----\n<public>\n-----END CERTIFICATE-----"


def configured(name: str, kinds: str, **kwargs: Any) -> None:
    case(name, kinds, "config", kwargs, {})


KEPT = "config kept"
REFUSED = "config refused"

configured("a_password", KEPT, app_id="app-1", app_password=PASSWORD)
configured("a_password_and_a_tenant", KEPT, app_id="app-1", app_password=PASSWORD, tenant_id="tenant-1")
configured("a_certificate", KEPT, app_id="app-1", certificate_thumbprint="AB01CD", certificate_private_key=KEY)
configured("a_certificate_and_its_public_half", KEPT, app_id="app-1", certificate_thumbprint="AB01CD", certificate_private_key=KEY, certificate_public=CERTIFICATE)
configured("an_empty_password", KEPT, app_id="app-1", app_password="")
configured("a_member_python_does_not_have", KEPT, app_id="app-1", app_password=PASSWORD, locale="fr-FR")
configured("a_password_and_a_thumbprint", REFUSED, app_id="app-1", app_password=PASSWORD, certificate_thumbprint="AB01CD")
configured("a_password_and_a_key", REFUSED, app_id="app-1", app_password=PASSWORD, certificate_private_key=KEY)
configured("a_thumbprint_alone", REFUSED, app_id="app-1", certificate_thumbprint="AB01CD")
configured("a_key_alone", REFUSED, app_id="app-1", certificate_private_key=KEY)
configured("no_credentials", REFUSED, app_id="app-1")
configured("a_public_certificate_with_a_password", REFUSED, app_id="app-1", app_password=PASSWORD, certificate_public=CERTIFICATE)
configured("a_public_certificate_alone", REFUSED, app_id="app-1", certificate_public=CERTIFICATE)
configured("no_app_id", REFUSED, app_password=PASSWORD)
configured("an_app_id_that_is_no_text", REFUSED, app_id=1, app_password=PASSWORD)
configured("a_tenant_that_is_null", REFUSED, app_id="app-1", app_password=PASSWORD, tenant_id=None)
