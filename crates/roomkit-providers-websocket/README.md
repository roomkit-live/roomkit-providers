# RoomKit WebSocket voice transport

`WebSocketRealtimeTransport` connects a realtime voice session to a participant's
upgraded WebSocket. An application supplies a `WebSocketConnection` with the
handshake headers. Its optional authenticator returns the participant metadata
before the first audio callback runs.

Clients send mono PCM16 as binary frames or JSON messages with type `audio` and
a base64 `data` field. Outbound audio defaults to binary. Choosing
`AudioFormat::Base64Json` encodes it as JSON. Other text frames from RoomKit
carry session notifications. The caller and the channel agree on sample rates.
