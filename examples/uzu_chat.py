"""Stream a local answer on Apple Silicon. The first run downloads the model."""

import argparse
import asyncio

from roomkit.providers.ai import AIContext, AIMessage
from roomkit_providers.llm.uzu import Uzu, UzuConfig


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("prompt")
    parser.add_argument("--model", default=UzuConfig().model, help="Uzu catalogue model ID")
    args = parser.parse_args()
    provider = Uzu(UzuConfig(model=args.model))
    try:
        context = AIContext(messages=[AIMessage(role="user", content=args.prompt)])
        async for text in provider.generate_stream(context):
            print(text, end="", flush=True)
        print()
    finally:
        await provider.close()


if __name__ == "__main__":
    asyncio.run(main())
