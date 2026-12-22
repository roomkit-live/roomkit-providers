"""Exercise the native Muse providers against loopback peers."""

import asyncio
import json
from contextlib import asynccontextmanager
from unittest import IsolatedAsyncioTestCase

import websockets
from roomkit.providers.ai import AIContext, AIImagePart, AIMessage, ProviderError
from roomkit.voice import AudioChunk
from roomkit_providers.image.meta import MetaImage, MetaImageConfig
from roomkit_providers.llm.meta import Meta, MetaConfig
from roomkit_providers.llm.muse_inference import MuseInference, MuseInferenceConfig
from roomkit_providers.media import VideoGenerationProvider, VideoRequest
from roomkit_providers.media.meta import MetaMedia, MetaMediaConfig
from roomkit_providers.stt.meta import MetaSttConfig, MetaSttProvider

KEY = "offline-muse-key-123456"


@asynccontextmanager
async def http(*responses):
    requests = []

    async def serve(reader, writer):
        heading = (await reader.readuntil(b"\r\n\r\n")).decode()
        length = next(
            (
                int(h.split(":")[1])
                for h in heading.lower().splitlines()
                if h.startswith("content-length:")
            ),
            0,
        )
        body = await reader.readexactly(length)
        reply = responses[len(requests)] if len(requests) < len(responses) else None
        requests.append((heading, body))
        if reply is None:
            writer.close()
            return
        status, reply = reply if isinstance(reply, tuple) else (200, reply)
        if isinstance(reply, str):
            mime = "text/event-stream"
            reply = reply.encode()
        elif isinstance(reply, bytes):
            mime = "video/mp4"
        else:
            reply = json.dumps(reply).encode()
            mime = "application/json"
        writer.write(
            (
                f"HTTP/1.1 {status} Response\r\nContent-Length: {len(reply)}\r\n"
                f"Content-Type: {mime}\r\nConnection: close\r\n\r\n"
            ).encode()
            + reply
        )
        await writer.drain()
        writer.close()
        await writer.wait_closed()

    async with asyncio.timeout(8), await asyncio.start_server(serve, "127.0.0.1", 0) as server:
        yield f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}/v1", requests


class MuseTests(IsolatedAsyncioTestCase):
    async def test_glimmer(self):
        async with http({"choices": [{"message": {"role": "assistant", "content": "hello"}}]}) as (
            url,
            wire,
        ):
            provider = MuseInference(MuseInferenceConfig(base_url=url))
            self.assertFalse(provider.supports_vision)
            self.assertFalse(provider.supports_response_schema)
            answer = await provider.generate(
                AIContext(messages=[AIMessage(role="user", content="Hi")])
            )
            self.assertEqual(answer.content, "hello")
            heading, data = wire[0]
            self.assertNotIn("authorization:", heading.lower())
            self.assertEqual(json.loads(data)["reasoning_effort"], "low")
            await provider.close()

    async def test_image_two(self):
        async with http({"data": [{"b64_json": "aGVsbG8="}]}) as (url, wire):
            config = MetaImageConfig(
                api_key=KEY, base_url=url, model="muse-image-2.0", safety_identifier="anon-user"
            )
            self.assertNotIn("anon-user", repr(config))
            provider = MetaImage(config)
            await provider.generate(
                "edit @Image1",
                size="1281x721",
                reference_images=[AIImagePart(url="meta-file://file-reference")],
            )
            heading, data = wire[0]
            self.assertIn("POST /v1/images/edits", heading)
            body = json.loads(data)
            self.assertEqual(body["images"], [{"file_id": "file-reference"}])
            self.assertNotIn("tool_enablement", body)
            self.assertEqual(body["size"], "1281x721")
            self.assertEqual(body["safety_identifier"], "anon-user")
            with self.assertRaises(ValueError):
                await provider.generate("draw", size="16x9")
            self.assertEqual(len(wire), 1)
            await provider.close()

    async def test_batch(self):
        async with http({"transcript": "bonjour"}) as (url, wire):
            provider = MetaSttProvider(MetaSttConfig(api_key=KEY, base_url=url))
            result = await provider.transcribe(AudioChunk(b"\0\0"))
            self.assertEqual(result.text, "bonjour")
            self.assertIn("POST /v1/asr/transcribe", wire[0][0])
            self.assertIn(b"RIFF", wire[0][1])
            await provider.close()

    async def test_live(self):
        resume = asyncio.Event()

        async def audio():
            yield AudioChunk(b"\0\0")
            await resume.wait()

        async def recognize(ws):
            hello = json.loads(await ws.recv())
            self.assertEqual(hello["mode"], "DIARIZATION")
            self.assertEqual(hello["languageBias"], ["French"])
            await ws.send('{"sessionId":"one"}')
            self.assertEqual(await ws.recv(), b"\0\0")
            await ws.send('{"type":"speechStart","turnId":1,"audioProcessedMs":0}')
            await ws.send('{"type":"transcript","transcript":"bon"}')
            self.assertEqual(json.loads(await ws.recv()), {"type": "endStream"})
            await ws.send('{"type":"speaker","label":"speaker_A"}')
            await ws.send('{"type":"speechComplete","turnId":1,"transcript":"bonjour"}')

        async with asyncio.timeout(8), websockets.serve(recognize, "127.0.0.1", 0) as server:
            url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/v1/asr/realtime"
            cfg = MetaSttConfig(
                api_key=KEY, realtime_url=url, mode="DIARIZATION", language_bias=["French"]
            )
            self.assertNotIn(KEY, cfg.model_dump_json())
            provider = MetaSttProvider(cfg)
            stream = provider.transcribe_stream(audio())
            self.assertTrue((await anext(stream)).is_speech_start)
            self.assertEqual((await anext(stream)).text, "bon")
            resume.set()
            final = await anext(stream)
            self.assertTrue(final.is_speech_end and final.is_final)
            self.assertEqual(final.segments[0].speaker, "A")
            self.assertEqual([event async for event in stream], [])
            await provider.close()

    async def test_job_resume_and_download(self):
        job = {"id": "video_abc", "status": "queued", "seconds": "10", "progress": 0}
        clip = b"\0\0\0\x18ftypmp42"
        async with http(
            job, dict(job, status="in_progress"), dict(job, status="completed", progress=100), clip
        ) as (url, wire):
            config = MetaMediaConfig(api_key=KEY, base_url=url)
            client = MetaMedia(config)
            request = VideoRequest(prompt="continue", previous_video={"video_id": "video_prev"})
            self.assertIsInstance(client, VideoGenerationProvider)
            saved = await client.create(request)
            await client.close()
            resumed = MetaMedia(config)
            ready = await resumed.wait(saved.id, interval=0.01, timeout_s=2)
            self.assertEqual(ready.status, "completed")
            self.assertEqual(await resumed.download(ready.id), clip)
            self.assertEqual(
                [h.split()[:2] for h, _ in wire],
                [
                    ["POST", "/v1/videos"],
                    ["GET", "/v1/videos/video_abc"],
                    ["GET", "/v1/videos/video_abc"],
                    ["GET", "/v1/videos/video_abc/content"],
                ],
            )
            body = json.loads(wire[0][1])
            self.assertEqual(body["duration"], 10)
            self.assertEqual(body["resolution"], "720p")
            self.assertEqual(body["model"], "muse-video-2.0")
            self.assertEqual(body["previous_video"], {"video_id": "video_prev"})
            self.assertNotIn("seconds", body)
            await resumed.close()

    async def test_no_resubmission_on_failure(self):
        failure = {"code": "content_policy_violation", "retryable": False}
        async with http(None, {"id": "video_abc", "status": "failed", "error": failure}) as (
            url,
            wire,
        ):
            client = MetaMedia(MetaMediaConfig(api_key=KEY, base_url=url))
            with self.assertRaises(ProviderError):
                await client.create(VideoRequest(prompt="test"))
            self.assertEqual(len(wire), 1)
            job = await client.wait("video_abc")
            self.assertEqual(job.error, failure)
            with self.assertRaises(ProviderError):
                await client.get("../unsafe")
            self.assertEqual(len(wire), 2)
            await client.close()

    async def test_sam_and_media(self):
        done = 'data: {"type":"response.completed"}\n\n'
        delta = 'data: {"type":"response.output_text.delta","delta":"<0f>"}\n\n'
        async with http(delta + done, done, delta) as (url, wire):
            client = MetaMedia(MetaMediaConfig(api_key=KEY, base_url=url))

            async def parts(model, media):
                return [s async for s in client.stream("fox", media, model=model)]

            self.assertEqual(await parts("sam-3.1", [{"video_file": "file-a"}]), ["<0f>"])
            self.assertEqual(
                await parts("sam-3.1", [{"image_url": "https://example.org/image"}]), []
            )
            with self.assertRaises(ProviderError):
                await parts("muse-ember-1.1", [{"file": "file-pdf"}, {"audio_file": "file-audio"}])
            self.assertEqual(
                json.loads(wire[0][1])["input"][0]["content"][1],
                {"type": "input_video", "file_id": "file-a"},
            )
            content = json.loads(wire[2][1])["input"][0]["content"]
            self.assertEqual(
                [c["type"] for c in content], ["input_text", "input_file", "input_audio"]
            )
            with self.assertRaises(ProviderError):
                await parts("sam-3.1", [{"audio_file": "file-audio"}])
            self.assertEqual(len(wire), 3)
            await client.close()

    async def test_discovery_and_hosted_pricing(self):
        models = [
            {"id": name}
            for name in ["muse-spark-1.3-contributor", "muse-ember-1.1", "muse-image-2.0"]
        ]
        async with http({"data": models}) as (url, wire):
            chat = Meta(MetaConfig(api_key=KEY, base_url=url, model="muse-ember-1.1"))
            self.assertEqual([m.id for m in await chat.list_models()], ["muse-ember-1.1"])
            self.assertEqual(chat.context_window, 1048576)
            self.assertEqual(chat.catalog_entry().pricing.cache_read_per_million, 0.002)
            self.assertEqual(len(wire), 1)
            await chat.close()

    async def test_live_cancellation_releases_microphone(self):
        stopped = asyncio.Event()

        async def audio():
            try:
                yield AudioChunk(b"\0\0")
                await asyncio.Event().wait()
            finally:
                stopped.set()

        async def listen(ws):
            await ws.recv()
            await ws.send('{"sessionId":"one"}')
            await ws.recv()
            await ws.send('{"type":"transcript","transcript":"partial"}')
            await ws.wait_closed()

        async with asyncio.timeout(5), websockets.serve(listen, "127.0.0.1", 0) as server:
            url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/v1/asr/realtime"
            provider = MetaSttProvider(MetaSttConfig(api_key=KEY, realtime_url=url))
            stream = provider.transcribe_stream(audio())
            self.assertEqual((await anext(stream)).text, "partial")
            await stream.aclose()
            await stopped.wait()
            await provider.close()

    async def test_audio_failure_is_propagated(self):
        async def broken():
            raise OSError("microphone disconnected")
            yield

        async with asyncio.timeout(5):
            provider = MetaSttProvider(MetaSttConfig(api_key=KEY))
            with self.assertRaisesRegex(OSError, "microphone disconnected"):
                await anext(provider.transcribe_stream(broken()))
            await provider.close()
