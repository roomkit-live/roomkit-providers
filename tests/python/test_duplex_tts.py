"""Full-duplex speech contracts over loopback WebSockets."""

import asyncio
import base64
import json
import secrets
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.providers.ai import ProviderError
from roomkit_providers.tts.rime import RimeTTSConfig, RimeTTSProvider


class Duplex(IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex(16)

    async def serve(self, peer, **options):
        server = await self.enterAsyncContext(websockets.serve(peer, "127.0.0.1", 0, **options))
        return f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}"

    async def rime(self, peer, **options):
        async def start(ws):
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {self.key}")
            self.assertEqual(ws.subprotocol, "rime.v1.json")
            await ws.send('{"ready":{"protocol":1}}')
            await peer(ws, json.loads(await ws.recv()))

        url = await self.serve(start, subprotocols=["rime.v1.json"])
        return RimeTTSProvider(RimeTTSConfig(api_key=self.key, websocket_url=url, **options))

    async def test_input_can_wait_for_audio(self):
        heard = asyncio.Event()
        requests = []

        async def peer(ws, start):
            requests.append(start)
            requests.append(json.loads(await ws.recv()))
            await ws.send('{"contextId":"other","done":{}}')
            await ws.send('{"audio":"AQID"}')
            requests.append(json.loads(await ws.recv()))
            requests.append(json.loads(await ws.recv()))
            await ws.send('{"audio":"BA==","done":{}}')

        async def source():
            yield "Hello "
            await asyncio.wait_for(heard.wait(), 2)
            yield "world."

        provider = await self.rime(peer, sample_rate=24000, time_scale_factor=0.8, model="mistv3")
        frames = []
        async for chunk in provider.synthesize_stream_input(source(), voice="alternate"):
            frames.append(chunk)
            if chunk.data:
                heard.set()
        self.assertEqual([x.data for x in frames], [bytes([1, 2]), bytes([3, 4]), b""])
        self.assertEqual([x.is_final for x in frames], [False, False, True])
        self.assertTrue(all(x.sample_rate == 24000 for x in frames))
        self.assertEqual([x.get("text") for x in requests], [None, "Hello ", "world.", None])
        self.assertEqual(len({x["contextId"] for x in requests}), 1)
        self.assertIn("end", requests[-1])
        start = requests[0]["start"]
        self.assertEqual(start["speaker"], "alternate")
        self.assertEqual(start["audioParameters"]["timeScaleFactor"], 0.8)
        self.assertEqual(start["splitStrategy"], "SPLIT_STRATEGY_ACCUMULATE_SENTENCE")

    async def test_presets_wav_and_language(self):
        async def peer(ws, request):
            self.assertEqual(request["start"]["text"], "Test.")
            self.assertEqual(request["start"]["language"], "en")
            await ws.send(json.dumps({"audio": base64.b64encode(bytes(320)).decode()}))
            await ws.send('{"done":{}}')

        self.assertEqual(RimeTTSProvider.available_voices()[0].id, "astra")
        provider = await self.rime(peer)
        result = await provider.synthesize("Test.")
        self.assertTrue(result.url.startswith("data:audio/wav;base64,"))
        self.assertEqual(result.transcript, "Test.")
        self.assertAlmostEqual(result.duration_seconds, 0.01)

    async def test_bad_samples_cancelled_and_service_errors(self):
        for reply, retry in [
            ({"audio": "AQ==", "done": {}}, False),
            ({"cancelled": {}}, False),
            ({"error": {"kind": "unavailable", "message": self.key}}, True),
            ({"error": {"kind": "invalid_input", "message": self.key}}, False),
        ]:

            async def peer(ws, request, reply=reply):
                await ws.send(json.dumps(reply))

            provider = await self.rime(peer)
            with self.assertRaises(ProviderError) as caught:
                await provider.synthesize("Test.")
            self.assertEqual(caught.exception.retryable, retry)
            self.assertNotIn(self.key, str(caught.exception))

    async def test_close_and_reader_cancellation(self):
        closed = asyncio.Queue()

        async def peer(ws, request):
            await ws.send('{"audio":"AQI="}')
            await ws.wait_closed()
            closed.put_nowait(None)

        provider = await self.rime(peer)
        first, second = provider.synthesize_stream("One."), provider.synthesize_stream("Two.")
        self.assertEqual((await anext(first)).data, (await anext(second)).data)
        await first.aclose()
        await asyncio.wait_for(closed.get(), 2)
        self.assertTrue(closed.empty())
        await provider.close()
        with self.assertRaises(ProviderError):
            await asyncio.wait_for(anext(second), 2)
        await asyncio.wait_for(closed.get(), 2)

    async def test_broken_source_releases_connection(self):
        closed = asyncio.Event()

        async def peer(ws, request):
            await ws.wait_closed()
            closed.set()

        async def source():
            yield "begin"
            raise ValueError("failed source")

        provider = await self.rime(peer)
        with self.assertRaisesRegex(ValueError, "failed source"):
            await anext(provider.synthesize_stream_input(source()))
        await asyncio.wait_for(closed.wait(), 2)

    async def test_http_refusal(self):
        async def peer(ws):
            self.fail("peer should reject upgrade")

        def reject(connection, request):
            return connection.respond(503, self.key)

        url = await self.serve(peer, process_request=reject)
        tts = RimeTTSProvider(RimeTTSConfig(api_key=self.key, websocket_url=url))
        with self.assertRaises(ProviderError) as caught:
            await tts.synthesize("Test.")
        self.assertEqual(caught.exception.status_code, 503)
        self.assertTrue(caught.exception.retryable)
        self.assertNotIn(self.key, str(caught.exception))

    async def test_grok_query_deltas_and_terminal_format(self):
        from urllib.parse import parse_qs, urlsplit

        from roomkit_providers.tts.grok import GrokTTSConfig, GrokTTSProvider

        async def source():
            yield "First "
            yield ""
            yield "second."

        async def peer(ws):
            self.assertEqual(ws.request.headers["Authorization"], f"Bearer {self.key}")
            query = parse_qs(urlsplit(ws.request.path).query)
            self.assertEqual(query["voice"], ["id +&?"])
            self.assertEqual(query["codec"], ["pcm"])
            for expected in ["First ", "second."]:
                self.assertEqual(
                    json.loads(await ws.recv()), {"type": "text.delta", "delta": expected}
                )
            self.assertEqual(json.loads(await ws.recv()), {"type": "text.done"})
            await ws.send('{"type":"audio.delta","delta":"AQI="}')
            await ws.send('{"type":"audio.done"}')

        url = await self.serve(peer)
        provider = GrokTTSProvider(GrokTTSConfig(api_key=self.key, codec="wav", ws_url=url))
        frames = [f async for f in provider.synthesize_stream_input(source(), voice="id +&?")]
        self.assertEqual([f.is_final for f in frames], [False, True])
        self.assertEqual(frames[0].data, bytes([1, 2]))
        self.assertEqual({f.format for f in frames}, {"pcm_s16le"})
