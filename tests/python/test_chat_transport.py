"""Authenticated requests from the actual Rust clients to a host's HTTP transport."""

import asyncio
import unittest
from importlib import import_module

import httpx2
from roomkit.providers.ai import AIContext, AIMessage, ProviderError
from roomkit_providers.llm.azure import AzureAI, AzureAIConfig
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig
from roomkit_providers.llm.polargrid import PolarGrid, PolarGridConfig

CLIENTS = (
    "OpenAI",
    "AzureAI",
    "OpenRouter",
    "Cerebras",
    "Kimi",
    "DeepSeek",
    "MiniMax",
    "Qwen",
    "LiteLLM",
    "VLLM",
    "XAI",
    "Meta",
)
CONTEXT = AIContext(messages=[AIMessage(role="user", content="hello")])
REPLY = {
    "id": "a",
    "model": "local",
    "object": "chat.completion",
    "created": 1,
    "choices": [
        {"index": 0, "message": {"role": "assistant", "content": "Hi"}, "finish_reason": "stop"}
    ],
}


class BlockingBody(httpx2.AsyncByteStream):
    def __init__(self):
        self.closed = asyncio.Event()

    async def __aiter__(self):
        yield b'data: {"choices":[{"index":0,"delta":{"content":"Hi"}}]}\n\n'
        await asyncio.Event().wait()

    async def aclose(self):
        self.closed.set()


class ChatTransportTests(unittest.IsolatedAsyncioTestCase):
    async def test_all_clients_send_through_the_supplied_transport(self):
        for name in CLIENTS:
            with self.subTest(name=name):
                vendor = "azure" if name == "AzureAI" else name.lower()
                module = import_module(f"roomkit_providers.llm.{vendor}")
                cls = getattr(module, name + "Config")
                settings = dict(
                    model="local", api_key="fixture", azure_endpoint="https://edge.example"
                )
                config = cls(**{k: v for k, v in settings.items() if k in cls.model_fields})
                requests = []

                def handler(request, seen=requests):
                    seen.append(request)
                    return httpx2.Response(200, json=REPLY)

                provider = getattr(module, name)(config, transport=httpx2.MockTransport(handler))
                self.addAsyncCleanup(provider.close)
                self.assertEqual((await provider.generate(CONTEXT)).content, "Hi")
                self.assertEqual(len(requests), 1)
                self.assertTrue(requests[0].url.path.endswith("/chat/completions"))
                self.assertIn(b"hello", requests[0].content)

    async def test_retry_redirect_credentials_and_listing_on_the_calling_loop(self):
        calls = []
        loop = asyncio.get_running_loop()

        async def token():
            return "delegated"

        async def handler(request):
            self.assertIs(asyncio.get_running_loop(), loop)
            calls.append(request)
            if len(calls) == 1:
                return httpx2.Response(503, headers={"Retry-After": "0.01"})
            if len(calls) == 2:
                return httpx2.Response(307, headers={"Location": "/new"})
            if request.method == "GET":
                return httpx2.Response(200, json={"data": [{"id": "local"}]})
            return httpx2.Response(200, json=REPLY)

        config = OpenAIConfig(token_source=token, model="local", max_retries=1)
        provider = OpenAI(config, transport=httpx2.MockTransport(handler))
        self.addAsyncCleanup(provider.close)
        self.assertEqual((await provider.generate(CONTEXT)).content, "Hi")
        self.assertEqual((await provider.list_models())[0].id, "local")
        self.assertEqual(
            [r.url.path for r in calls], ["/v1/chat/completions"] * 2 + ["/new", "/v1/models"]
        )
        self.assertTrue(all(r.headers["authorization"] == "Bearer delegated" for r in calls))

    async def test_azure_key_stays_on_the_original_origin(self):
        calls = []

        def redirect(request):
            calls.append(request)
            if len(calls) == 1:
                return httpx2.Response(307, headers={"Location": "/local"})
            if len(calls) == 2:
                return httpx2.Response(307, headers={"Location": "https://other.example/new"})
            return httpx2.Response(200, json=REPLY)

        provider = AzureAI(
            AzureAIConfig(api_key="fixture", model="local", azure_endpoint="https://edge.example"),
            transport=httpx2.MockTransport(redirect),
        )
        self.addAsyncCleanup(provider.close)
        await provider.generate(CONTEXT)
        self.assertEqual([r.headers.get("api-key") for r in calls], ["fixture", "fixture", None])

    async def test_policy_refusal_is_final_and_private(self):
        calls = []

        async def refuse(request):
            calls.append(request)
            raise ValueError("sensitive reason")

        provider = OpenAI(
            OpenAIConfig(api_key="fixture", model="local", max_retries=2),
            transport=httpx2.MockTransport(refuse),
        )
        self.addAsyncCleanup(provider.close)
        with self.assertRaises(ProviderError) as raised:
            await provider.generate(CONTEXT)
        self.assertTrue(raised.exception.before_request)
        self.assertFalse(raised.exception.retryable)
        self.assertNotIn("sensitive", str(raised.exception))
        self.assertEqual(len(calls), 1)

    async def test_streaming_and_immediate_close(self):
        body = BlockingBody()

        def handler(request):
            return httpx2.Response(200, headers={"Content-Type": "text/event-stream"}, stream=body)

        provider = OpenAI(
            OpenAIConfig(api_key="fixture", model="local"), transport=httpx2.MockTransport(handler)
        )
        self.addAsyncCleanup(provider.close)
        stream = provider.generate_structured_stream(CONTEXT)
        async with asyncio.timeout(3):
            self.assertEqual((await anext(stream)).text, "Hi")
            await stream.aclose()
            await body.closed.wait()

    async def test_cancelling_one_request_does_not_stop_another(self):
        started = asyncio.Event()
        stopped = asyncio.Event()

        async def handle(request):
            if not started.is_set():
                started.set()
                try:
                    await asyncio.Event().wait()
                finally:
                    stopped.set()
            return httpx2.Response(200, json=REPLY)

        provider = OpenAI(
            OpenAIConfig(api_key="fixture", model="local"), transport=httpx2.MockTransport(handle)
        )
        self.addAsyncCleanup(provider.close)
        async with asyncio.timeout(3):
            task = asyncio.create_task(provider.generate(CONTEXT))
            await started.wait()
            self.assertEqual((await provider.generate(CONTEXT)).content, "Hi")
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            self.assertTrue(stopped.is_set())

    async def test_connected_region_is_the_configured_edge(self):
        provider = PolarGrid(PolarGridConfig(api_key="fixture", region="yul-02"))
        self.addAsyncCleanup(provider.close)
        region = await provider.connected_region()
        self.assertEqual(region.id, "yul-02")
        self.assertIn(region, provider.available_regions())
