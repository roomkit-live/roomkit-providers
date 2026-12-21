"""Exercise both sides of the single-frame bridge without a vendor account."""

import base64
import json
import unittest

import httpx2
from roomkit.providers.ai import ProviderError, ResponseSchemaError
from roomkit.video import VideoFrame
from roomkit_providers.vision import (
    GeminiVision,
    GeminiVisionConfig,
    OpenAIVision,
    OpenAIVisionConfig,
)

SCHEMA = {
    "type": "object",
    "properties": {"is_visible": {"type": "boolean"}},
    "required": ["is_visible"],
    "additionalProperties": False,
}
FRAME = VideoFrame(data=b"\x00" * 3, width=1, height=1, codec="raw_rgb24")
DOC = '{"is_visible":true}'


class VisionTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.requests = []
        self.replies = []

    def reply(self, request):
        self.requests.append(request)
        return self.replies.pop(0)

    async def test_frame_detail_schema_and_reasoning(self):
        config = OpenAIVisionConfig(
            api_key="placeholder",
            model="gpt-5",
            base_url="https://api.openai.com/v1",
            detail="high",
        )
        client = OpenAIVision(config, transport=httpx2.MockTransport(self.reply))
        self.addAsyncCleanup(client.close)
        choice = {"message": {"content": "<think>hidden</think>" + DOC}, "finish_reason": "stop"}
        self.replies.append(
            httpx2.Response(
                200,
                json={"choices": [choice], "usage": {"prompt_tokens": 11, "completion_tokens": 8}},
            )
        )
        result = await client.analyze_frame(FRAME, prompt="Visible?", response_schema=SCHEMA)
        self.assertEqual(result.description, DOC)
        self.assertEqual(result.metadata["usage"], {"prompt_tokens": 11, "completion_tokens": 8})
        sent = json.loads(self.requests[0].content)
        self.assertNotIn("temperature", sent)
        self.assertEqual(sent["max_completion_tokens"], 100)
        self.assertEqual(sent["response_format"]["json_schema"]["schema"], SCHEMA)
        content = sent["messages"][0]["content"]
        self.assertEqual(content[0]["text"], "Visible?")
        image = content[1]["image_url"]
        self.assertEqual(image["detail"], "high")
        prefix, data = image["url"].split(",", 1)
        self.assertEqual(prefix, "data:image/jpeg;base64")
        self.assertTrue(base64.b64decode(data, validate=True).startswith(b"\xff\xd8"))

    async def test_unsupported_before_network(self):
        client = OpenAIVision(
            OpenAIVisionConfig(supports_response_schema=False),
            transport=httpx2.MockTransport(self.reply),
        )
        self.addAsyncCleanup(client.close)
        with self.assertRaises(ResponseSchemaError):
            await client.analyze_frame(FRAME, response_schema=SCHEMA)
        self.assertEqual(self.requests, [])

    async def test_only_automatic_budget_is_removed_and_remembered(self):
        client = GeminiVision(
            GeminiVisionConfig(api_key="placeholder", extra_config={"top_p": 0.8}),
            transport=httpx2.MockTransport(self.reply),
        )
        self.addAsyncCleanup(client.close)
        parts = [{"text": "private", "thought": True}, {"text": DOC[:7]}, {"text": DOC[7:]}]
        response = {"candidates": [{"content": {"parts": parts}, "finishReason": "STOP"}]}
        self.replies = [
            httpx2.Response(400, json={"error": {"message": "budget"}}),
            httpx2.Response(200, json=response),
            httpx2.Response(200, json=response),
        ]
        for _ in range(2):
            result = await client.analyze_frame(FRAME, response_schema=SCHEMA)
            self.assertEqual(result.description, DOC)
        configs = [json.loads(r.content)["generationConfig"] for r in self.requests]
        self.assertEqual(configs[0].pop("thinkingConfig"), {"thinkingBudget": 0})
        self.assertEqual(configs[0]["topP"], 0.8)
        self.assertEqual(configs[0]["responseJsonSchema"], SCHEMA)
        self.assertEqual(configs, [configs[0]] * 3)

    async def test_user_budget_and_refusal(self):
        config = GeminiVisionConfig(
            api_key="placeholder", extra_config={"thinking_config": {"thinking_budget": 2}}
        )
        client = GeminiVision(config, transport=httpx2.MockTransport(self.reply))
        self.addAsyncCleanup(client.close)
        self.replies = [
            httpx2.Response(400, json={"error": {"message": "budget"}}),
            httpx2.Response(200, json={"promptFeedback": {"blockReason": "SAFETY"}}),
        ]
        with self.assertRaises(ProviderError) as caught:
            await client.analyze_frame(FRAME)
        self.assertEqual(caught.exception.status_code, 400)
        self.assertEqual(len(self.requests), 1)
        with self.assertRaises(ResponseSchemaError) as blocked:
            await client.analyze_frame(FRAME, response_schema=SCHEMA)
        self.assertEqual(blocked.exception.reason, "refusal")

    async def test_cross_origin_redirect_drops_the_resource_key(self):
        client = GeminiVision(
            GeminiVisionConfig(api_key="placeholder"), transport=httpx2.MockTransport(self.reply)
        )
        self.addAsyncCleanup(client.close)
        self.replies = [
            httpx2.Response(307, headers={"Location": "https://other.example/v1"}),
            httpx2.Response(200, json={"candidates": []}),
        ]
        await client.analyze_frame(FRAME)
        self.assertIn("x-goog-api-key", self.requests[0].headers)
        self.assertNotIn("x-goog-api-key", self.requests[1].headers)
