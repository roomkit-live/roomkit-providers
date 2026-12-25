import asyncio

from roomkit_providers.voice import _twilio_ws as twilio_ws


class TestTwilioWriteQueueIsBounded:
    def test_the_bound_is_a_sane_amount_of_speech(self) -> None:
        seconds = twilio_ws._MAX_QUEUED_FRAMES * 0.02
        assert 5 <= seconds <= 60

    async def test_frames_are_dropped_once_the_socket_stops_draining(self) -> None:
        backend = twilio_ws.TwilioWebSocketBackend()

        class _NeverDrains:
            async def send_json(self, msg: dict) -> None:
                await asyncio.sleep(3600)

        backend.bind_websocket(_NeverDrains())
        assert backend._write_queue is not None

        for _ in range(twilio_ws._MAX_QUEUED_FRAMES + 100):
            backend._write_queue.put_nowait({"event": "media"})

        # The producer refuses to add more once the bound is reached.
        before = backend._write_queue.qsize()
        session = type("S", (), {"room_id": "r1", "id": "s1"})()
        await backend._send_mulaw_frame(session, b"\x00" * 320)
        assert backend._write_queue.qsize() == before
        assert backend._dropped_frames >= 1

        await backend.close()
