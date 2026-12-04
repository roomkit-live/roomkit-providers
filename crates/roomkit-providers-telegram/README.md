# roomkit-providers-telegram

The Telegram provider of RoomKit Providers: RoomKit's Python
`TelegramBotProvider` and `TelegramBotAPI` in Rust. It sends a room's
message to a Telegram chat through the Bot API, its Markdown rendered as
Telegram shows it, checks the secret token Telegram puts on a webhook, and
reads what a webhook brings.

```rust,no_run
use roomkit_providers_telegram::{TelegramBot, TelegramConfig};

let config = TelegramConfig {
    webhook_secret: Some("webhook-secret".to_owned()),
    ..TelegramConfig::new("123456:bot-token")
};
let provider = TelegramBot::new(config)?;
# Ok::<(), roomkit_ai::ProviderError>(())
```

- A text's Markdown is rendered as telegramify-markdown 1.4.2 renders it
  (ported on pulldown-cmark; its MIT notice is
  `LICENSE-telegramify-markdown`), split under Telegram's limit, a long
  code block sent as a document; with `rich_messages`, it is sent as Bot
  API 10.1 Rich Messages first.
- A media, a location, a video or an audio is sent by its own method; a
  rich message's buttons as an inline keyboard; a composite part by part,
  in order.
- `TelegramBotApi` holds the Bot API's other methods (the bot's identity,
  the webhook, typing, edits, files); `TelegramBot` derefs to it.
- `parse_telegram_webhook` and the other readers read a webhook as
  Python's functions of the same names.

The crate's tests replay the cases captured on RoomKit's Python provider
and on telegramify-markdown (`tests/fixtures`, written by
`scripts/generate_telegram_cases.py` and
`scripts/generate_telegram_render_cases.py`).
