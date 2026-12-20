"""Explicit account checks. AssemblyAI makes one billable generation without executing tools."""

import argparse
import asyncio
import os

from pydantic import SecretStr
from roomkit.providers.ai import AIContext, AIMessage, AITool, ProviderError, StreamToolCall
from roomkit_providers.llm.mistral import Mistral, MistralConfig
from roomkit_providers.llm.openai import OpenAI, OpenAIConfig


def credential(variable: str) -> SecretStr:
    value = os.getenv(variable)
    if not value:
        raise SystemExit(f"Set {variable} to check this account")
    return SecretStr(value)


async def assemblyai() -> None:
    provider = OpenAI(OpenAIConfig.assemblyai_gemma(credential("ASSEMBLYAI_API_KEY")))
    tool = AITool(
        name="lookup_order",
        description="Look up an order by its number",
        parameters={
            "type": "object",
            "properties": {"number": {"type": "string"}},
            "required": ["number"],
        },
    )
    context = AIContext(
        messages=[AIMessage(role="user", content="Call lookup_order for order 1042.")],
        tools=[tool],
    )
    try:
        calls = [
            part
            async for part in provider.generate_structured_stream(context)
            if isinstance(part, StreamToolCall)
        ]
        if not any(
            c.name == tool.name and c.arguments == {"number": "1042"} and not c.partial
            for c in calls
        ):
            raise SystemExit("Gemma did not return the expected function and arguments")
        print("AssemblyAI Gemma 4 31B returned the expected streamed tool call")
    finally:
        await provider.close()


async def mistral() -> None:
    provider = Mistral(MistralConfig(api_key=credential("MISTRAL_API_KEY")))
    try:
        ids = sorted(m.id for m in await provider.list_models() if "voxtral" in m.id.lower())
        if not ids:
            raise SystemExit("No Voxtral model IDs were returned for this account")
        print(*ids, sep="\n")
    finally:
        await provider.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", choices=["assemblyai", "mistral"])
    args = parser.parse_args()
    try:
        asyncio.run(assemblyai() if args.service == "assemblyai" else mistral())
    except ProviderError as exc:
        raise SystemExit(f"{args.service} request failed (status {exc.status_code})") from None


if __name__ == "__main__":
    main()
