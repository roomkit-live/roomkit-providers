"""The email providers (RFC Appendix A.2), one module per vendor.

Each is a RoomKit ``EmailProvider``: it is given to RoomKit's
``EmailChannel`` as RoomKit's own is. A vendor's module holds its class and
its configuration, under the vendor's own name.

What every email provider here shares is written once, in this package: a
send crosses to the contract the Rust providers implement, and what they
answer comes back as RoomKit's ``ProviderResult``, the time the send's
request took written on the telemetry the channel hands the provider.
"""

__all__: list[str] = []
