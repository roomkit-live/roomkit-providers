"""The application's transport owns the whole paid generation."""

import asyncio
import unittest

import httpx2
from roomkit.providers.ai.base import AIImagePart
from roomkit.providers.image import ImageGenerationError
from roomkit.providers.meta import MetaImageConfig
from roomkit_providers.image.azure import AzureImage, AzureImageConfig
from roomkit_providers.image.meta import MetaImage
from roomkit_providers.image.openai import OpenAIImage, OpenAIImageConfig
from roomkit_providers.image.openrouter import OpenRouterImage, OpenRouterImageConfig
from test_image_providers import KEY, PNG


def answer() -> httpx2.Response:
    return httpx2.Response(200, json={"data": [{"b64_json": PNG, "media_type": "image/png"}]})


class ImageTransportTests(unittest.IsolatedAsyncioTestCase):
    async def test_deployment_and_edit_share_the_resource_and_transport(self) -> None:
        seen = []

        def handle(request: httpx2.Request) -> httpx2.Response:
            seen.append(request)
            return answer()

        config = AzureImageConfig(
            api_key=KEY, azure_endpoint="https://host.example/openai/v1", model="paint"
        )
        provider = AzureImage(config, transport=httpx2.MockTransport(handle))
        self.addAsyncCleanup(provider.close)
        self.assertEqual(provider.available_models(), [])
        self.assertEqual(len(await provider.generate("one")), 1)
        image = AIImagePart(url=f"data:image/png;base64,{PNG}")
        await provider.generate("two", reference_images=[image])
        self.assertEqual(len(seen), 2)
        for operation, request in zip(["generations", "edits"], seen, strict=True):
            self.assertEqual(
                str(request.url),
                f"https://host.example/openai/deployments/paint/images/{operation}?api-version=2025-04-01-preview",
            )
            self.assertEqual(request.headers["api-key"], KEY)
            self.assertNotIn("Authorization", request.headers)
        self.assertIn("multipart/form-data", seen[1].headers["content-type"])
        self.assertIn(b"\x89PNG", seen[1].content)
        with self.assertRaises(ImageGenerationError) as caught:
            await provider.generate("two", n=2)
        self.assertEqual(caught.exception.provider, "azure")
        self.assertIn("azure returned 1", str(caught.exception))

    async def test_parallel_attempts_finish_independently(self) -> None:
        both = asyncio.Event()
        requests = []

        async def handle(request: httpx2.Request) -> httpx2.Response:
            requests.append(request)
            if len(requests) == 2:
                both.set()
            await both.wait()
            return answer()

        config = OpenRouterImageConfig(api_key=KEY, model="google/gemini-3.1-flash-image")
        provider = OpenRouterImage(config, transport=httpx2.MockTransport(handle))
        self.addAsyncCleanup(provider.close)
        async with asyncio.timeout(5):
            self.assertEqual(len(await provider.generate("pair", n=2)), 2)
        self.assertEqual(len(requests), 2)

    async def test_attempt_billing_and_no_retry(self) -> None:
        for error, status in [
            (ValueError, "failed"),
            (httpx2.ConnectTimeout, "failed"),
            (httpx2.ReadTimeout, "unknown"),
        ]:
            with self.subTest(error=error):
                requests = []

                def fail(
                    request: httpx2.Request, requests=requests, error=error
                ) -> httpx2.Response:
                    requests.append(request)
                    raise error("private transport detail")

                provider = OpenAIImage(
                    OpenAIImageConfig(api_key=KEY, model="gpt-image-2"),
                    transport=httpx2.MockTransport(fail),
                )
                self.addAsyncCleanup(provider.close)
                with self.assertRaises(ImageGenerationError) as caught:
                    await provider.generate("one")
                self.assertEqual(len(requests), 1)
                self.assertEqual(caught.exception.attempts[0].status, status)
                self.assertNotIn("private transport detail", str(caught.exception))

    async def test_sdk_config_without_optional_safety_identifier(self) -> None:
        requests = []

        def handle(request: httpx2.Request) -> httpx2.Response:
            requests.append(request)
            return answer()

        provider = MetaImage(MetaImageConfig(api_key=KEY), transport=httpx2.MockTransport(handle))
        self.addAsyncCleanup(provider.close)
        self.assertEqual(len(await provider.generate("one")), 1)
        self.assertNotIn(b"safety_identifier", requests[0].content)
