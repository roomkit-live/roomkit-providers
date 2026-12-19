"""RoomKit audio tracks over a local HTTP receiver, through the installed wheel."""

import asyncio
import unittest

from fake_endpoint import Fake, Whole
from roomkit import RoomKit, VoiceChannel
from roomkit.providers.ai import ProviderError
from roomkit.voice import AudioFrame
from roomkit.voice.backends.mock import MockVoiceBackend
from roomkit_providers.audio_telemetry import AudioTelemetry


class AudioTelemetryTests(unittest.IsolatedAsyncioTestCase):
    async def test_channel_and_an_independent_pcm_source(self):
        backend = MockVoiceBackend()
        kit = RoomKit(voice=backend)
        self.addAsyncCleanup(kit.close)
        channel = VoiceChannel("calls", backend=backend)
        kit.register_channel(channel)
        room = await kit.create_room()
        await kit.attach_channel(room.id, "calls")
        session = await kit.join(room.id, "calls", participant_id="private")

        async with Fake() as receiver:
            receiver.answer(Whole(200, {}, b""), Whole(200, {}, b""))
            url = f"http://127.0.0.1:{receiver.port}/v1/ingest"
            caller = AudioTelemetry(url, "demo", "in", 8000)
            peer = AudioTelemetry(url, "demo", "peer", 48000, offset_ms=400)
            accepted = []

            def capture(current, frame):
                if current is session:
                    accepted.append(caller.push_frame(frame))

            channel.add_media_tap(capture)
            audio = AudioFrame(data=b"\x01\x02\x03\x04", sample_rate=8000)
            await backend.simulate_audio_received(session, audio)
            self.assertEqual(accepted, [True])
            self.assertTrue(peer.push_pcm(b"\x34\x12", 48000))
            stereo = AudioFrame(data=b"\x04\x00\x08\x00", channels=2, sample_rate=48000)
            self.assertTrue(peer.push_frame(stereo))
            await asyncio.gather(caller.close(), peer.close())
            self.assertFalse(caller.push_frame(audio))
            await caller.close()
            self.assertEqual(len(receiver.seen), 2)
            inbound, other = sorted(receiver.seen, key=lambda r: r.target)
            self.assertEqual(inbound.method, "POST")
            self.assertEqual(inbound.target, "/v1/ingest?source=demo&track=in&offset_ms=0")
            self.assertEqual(inbound.headers["content-type"], "audio/L16; rate=8000; channels=1")
            self.assertEqual(inbound.body, b"\x02\x01\x04\x03")
            self.assertEqual(other.target, "/v1/ingest?source=demo&track=peer&offset_ms=400")
            self.assertEqual(other.body, b"\x12\x34\x00\x06")

    async def test_refusal_is_reported_outside_the_callback(self):
        async with Fake() as receiver:
            receiver.answer(Whole(503, {}, b"private"))
            sink = AudioTelemetry(f"http://127.0.0.1:{receiver.port}", "s", "t", 16000)
            self.assertTrue(sink.push_pcm(bytes(640), 16000))
            with self.assertRaisesRegex(ProviderError, "503") as error:
                await sink.close()
            self.assertEqual(error.exception.status_code, 503)
            self.assertFalse(error.exception.before_request)
            self.assertNotIn("private", str(error.exception))

    async def test_invalid_frame_ends_the_track_without_uploading(self):
        async with Fake() as receiver:
            sink = AudioTelemetry(f"http://127.0.0.1:{receiver.port}", "s", "t", 16000)
            self.assertFalse(sink.push_frame(AudioFrame(data=bytes(4), sample_rate=8000)))
            with self.assertRaisesRegex(ProviderError, "aligned PCM"):
                await sink.close()
            self.assertEqual(receiver.seen, [])
