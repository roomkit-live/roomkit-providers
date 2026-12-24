"""Exercise the public speech interface against a loopback HTTP service."""

import asyncio
import base64
import io
import json
import secrets
import threading
import unittest
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from xml.etree import ElementTree

from roomkit.providers.ai import ProviderError
from roomkit_providers.tts.azure_speech import AzureSpeechTTSConfig, AzureSpeechTTSProvider
from roomkit_providers.tts.fluxions import FluxionsTTSConfig, FluxionsTTSProvider


class Service(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.key = secrets.token_hex()
        self.replies = []
        self.requests = []
        requests, replies = self.requests, self.replies

        class Peer(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_GET(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                requests.append((self.path, self.headers, body))
                status, data = replies.pop(0) if replies else (500, b"unexpected request")
                if callable(data):
                    data()
                    return
                parts = data if isinstance(data, list) else [data]
                self.send_response(status)
                self.send_header("request-id", f"speech-{len(requests)}")
                self.send_header("Transfer-Encoding", "chunked")
                self.send_header("Connection", "close")
                self.end_headers()
                for part in parts:
                    if part:
                        self.wfile.write(f"{len(part):X}\r\n".encode() + part + b"\r\n")
                self.wfile.write(b"0\r\n\r\n")

            do_POST = do_GET
            do_DELETE = do_GET

        server = ThreadingHTTPServer(("127.0.0.1", 0), Peer)
        self.url = f"http://127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)

    def azure(self, **kwargs):
        config = AzureSpeechTTSConfig(api_key=self.key, endpoint=self.url + "/speech", **kwargs)
        self.assertNotIn(self.key, repr(config))
        self.assertNotIn(self.key, config.model_dump_json())
        return AzureSpeechTTSProvider(config)

    async def test_ssml_and_pcm(self):
        provider = self.azure(sample_rate=22050, style='test" &', rate="+10%")
        self.replies.append((200, b"12345"))
        text = "Read <this> & that."
        result = await provider.synthesize(text + "\x01", voice="en-GB-Test")
        path, headers, data = self.requests[0]
        self.assertEqual(path, "/speech")
        self.assertTrue(headers["Ocp-Apim-Subscription-Key"] == self.key)
        self.assertIsNone(headers["Authorization"])
        self.assertEqual(headers["X-Microsoft-OutputFormat"], "raw-22050hz-16bit-mono-pcm")
        root = ElementTree.fromstring(data)
        self.assertEqual(root.get("{http://www.w3.org/XML/1998/namespace}lang"), "en-GB")
        self.assertEqual(root[0].get("name"), "en-GB-Test")
        self.assertEqual(root[0][0].get("style"), 'test" &')
        self.assertEqual(root[0][0][0].get("rate"), "+10%")
        self.assertEqual(root[0][0][0].text, text)
        with wave.open(io.BytesIO(base64.b64decode(result.url.split(",")[1]))) as clip:
            self.assertEqual(clip.getframerate(), 22050)
            self.assertEqual(clip.readframes(3), b"1234")

    async def test_silence_and_refusals(self):
        tts = self.azure()
        frames = [chunk async for chunk in tts.synthesize_stream("\x01  ")]
        self.assertEqual([(c.is_final, c.data) for c in frames], [(True, b"")])
        self.assertFalse(self.requests)
        for status, retryable in [(400, False), (429, True), (503, True)]:
            self.replies.append((status, self.key.encode()))
            with self.assertRaises(ProviderError) as raised:
                await tts.synthesize("test")
            error = raised.exception
            self.assertEqual(error.status_code, status)
            self.assertEqual(error.provider, "AzureSpeechTTS")
            self.assertIs(error.retryable, retryable)
            self.assertNotIn(self.key, str(error))

    def test_refuses_unsafe_or_invalid_config(self):
        for opts in [
            {},
            {"region": "bad/host"},
            {"region": "west", "endpoint": self.url},
            {"endpoint": "http://example.org"},
            {"endpoint": "https://user@host"},
            {"region": "west", "voice": "custom"},
            {"region": "west", "rate": "0fast"},
            {"region": "west", "sample_rate": 12000},
            {"region": "west", "language": "en_uk"},
            {"region": "west", "timeout": 0},
        ]:
            with self.subTest(opts=opts), self.assertRaises(ValueError):
                AzureSpeechTTSProvider(AzureSpeechTTSConfig(api_key=self.key, **opts))

    async def test_fluxions_catalog_and_one_refresh_on_404(self):
        tts = FluxionsTTSProvider(
            FluxionsTTSConfig(
                api_key=self.key,
                base_url=self.url,
                temperature=0.4,
                verify_chunks=True,
            )
        )
        for voice_id, status in [("first", 404), ("second", 200)]:
            entry = {"id": "maeve", "voice_id": voice_id, "gender": "female", "style": "calm"}
            hosted = {"voices": [entry, {"voice_id": "private", "hidden": True}]}
            mine = {"voices": [entry, {"voice_id": "own"}]}
            self.replies.extend(
                [
                    (200, json.dumps(hosted).encode()),
                    (200, json.dumps(mine).encode()),
                    (status, b"1234"),
                ]
            )
        await tts.warmup()
        voices = await tts.list_voices()
        self.assertEqual([v.id for v in voices], ["maeve", "own"])
        self.assertEqual(voices[0].attributes, {"style": "calm"})
        frames = [c async for c in tts.synthesize_stream("test")]
        self.assertEqual([(c.is_final, c.data) for c in frames], [(False, b"1234"), (True, b"")])
        self.assertEqual(
            [r[0] for r in self.requests],
            ["/vui/voices", "/vui/v1/voices/mine", "/vui/v1/tts?stream=1"] * 2,
        )
        self.assertTrue(all(h["Authorization"] == self.key for _, h, _ in self.requests))
        body = json.loads(self.requests[-1][2])
        self.assertEqual(
            body,
            {
                "input": "test",
                "voice": "second",
                "response_format": "pcm",
                "temperature": 0.4,
                "verify_chunks": True,
            },
        )
        self.replies.extend([(404, b""), (503, b"")])
        with self.assertRaises(ProviderError) as error:
            await asyncio.wait_for(tts.synthesize("again"), 4)
        self.assertEqual(error.exception.status_code, 503)

    async def test_voxtral_presets_paged_voices_and_stream_errors(self):
        from roomkit_providers.tts.voxtral import VoxtralTTSConfig, VoxtralTTSProvider

        presets = VoxtralTTSProvider.available_voices()
        self.assertEqual((presets[0].id, presets[0].name), ("voice_478", "Sheila"))
        tts = VoxtralTTSProvider(VoxtralTTSConfig(api_key=self.key, base_url=self.url))
        page1 = {"data": [{"slug": "one", "languages": ["en_us"]}], "next_page_token": "a+b"}
        page2 = {"data": [{"id": "own", "languages": ["en", "de"]}]}
        self.replies.extend([(200, json.dumps(page).encode()) for page in (page1, page2)])
        voices = await tts.list_voices()
        self.assertEqual(
            [(v.id, v.language) for v in voices], [("one", "en-US"), ("own", "multilingual")]
        )
        self.assertEqual(len(await tts.list_voices(language="en-US")), 1)
        self.assertIn("page_token=a%2Bb", self.requests[1][0])
        self.assertEqual(len(self.requests), 2)
        self.replies.extend(
            [
                (503, b"error"),
                (200, b'data: {"type":"speech.audio.delta","audio_data":"AAAAAA=="}\n'),
            ]
        )
        for status in [503, None]:
            with self.assertRaises(ProviderError) as caught:
                await tts.synthesize("sample")
            self.assertEqual(caught.exception.status_code, status)
            self.assertTrue(caught.exception.retryable)
        self.assertEqual(self.requests[-1][0], "/v1/audio/speech")
        self.assertTrue(self.requests[-1][1]["Authorization"] == "Bearer " + self.key)

    async def test_refused_connections_and_read_timeouts_are_retryable(self):
        import socket
        import time

        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            url = f"http://127.0.0.1:{sock.getsockname()[1]}"
            provider = AzureSpeechTTSProvider(
                AzureSpeechTTSConfig(api_key=self.key, endpoint=url + "/private", timeout=0.25)
            )
            with self.assertRaises(ProviderError) as refused:
                await provider.synthesize("private")
            self.assertIsNone(refused.exception.status_code)
            self.assertTrue(refused.exception.retryable)
            self.assertNotIn("private", str(refused.exception))
        provider = self.azure(timeout=0.04, connect_timeout=1)
        self.replies.append((200, lambda: time.sleep(0.25)))
        with self.assertRaises(ProviderError) as timeout:
            await provider.synthesize("sample")
        self.assertTrue(timeout.exception.retryable)

    async def test_separate_chunks_keep_whole_samples(self):
        provider = self.azure()
        self.replies.append((200, [b"a", b"bc", b"d", b"e"]))
        frames = [f async for f in provider.synthesize_stream("sample")]
        self.assertTrue(all(len(f.data) % 2 == 0 for f in frames))
        self.assertEqual(b"".join(f.data for f in frames), b"abcd")
        self.assertEqual([f.is_final for f in frames].count(True), 1)
        self.assertTrue(frames[-1].is_final)

    async def test_grok_complete_and_streaming_formats(self):
        from roomkit_providers.tts.grok import GROK_VOICES, GrokTTSConfig, GrokTTSProvider

        self.assertIn("eve", GROK_VOICES)
        for codec, mime, fmt in [
            ("pcm", "audio/pcm", "pcm_s16le"),
            ("wav", "audio/wav", "pcm_s16le"),
            ("mulaw", "audio/basic", "mulaw"),
            ("alaw", "audio/alaw", "alaw"),
            ("mp3", "audio/mpeg", "mp3"),
        ]:
            provider = GrokTTSProvider(
                GrokTTSConfig(api_key=self.key, base_url=self.url + "/v1", codec=codec)
            )
            data = bytes(480)
            if codec == "wav":
                data = b"RIFF" + bytes(40) + data
            self.replies.extend([(200, data), (200, [b"a", b"bcd"])])
            clip = await provider.synthesize("Test.", voice="ara")
            self.assertEqual(clip.mime_type, mime)
            self.assertEqual(clip.duration_seconds, 0.01 if codec in ("pcm", "wav") else None)
            path, headers, body = self.requests[-1]
            self.assertEqual(path, "/v1/tts")
            self.assertEqual(headers["Authorization"], f"Bearer {self.key}")
            self.assertEqual(json.loads(body)["voice_id"], "ara")
            output = json.loads(body)["output_format"]
            self.assertEqual(output["codec"], codec)
            self.assertEqual("bit_rate" in output, codec == "mp3")
            frames = [f async for f in provider.synthesize_stream("Test.")]
            self.assertEqual(b"".join(f.data for f in frames), b"abcd")
            self.assertEqual({f.format for f in frames}, {fmt})
            self.assertTrue(frames[-1].is_final)
            self.assertEqual(
                json.loads(self.requests[-1][2])["output_format"]["codec"],
                "pcm" if codec == "wav" else codec,
            )
            await provider.close()

    async def test_grok_status_and_retryability(self):
        from roomkit_providers.tts.grok import GrokTTSConfig, GrokTTSProvider

        provider = GrokTTSProvider(GrokTTSConfig(api_key=self.key, base_url=self.url))
        for status in (400, 429, 500):
            self.replies.append((status, self.key.encode()))
            with self.assertRaises(ProviderError) as caught:
                await anext(provider.synthesize_stream("Test."))
            self.assertEqual(caught.exception.status_code, status)
            self.assertEqual(caught.exception.retryable, status != 400)
            self.assertNotIn(self.key, str(caught.exception))
