# How the repository is built

## Goals

- **One implementation per provider.** A provider's wire format, streaming,
  retries and failures are written once, in Rust.
- **What a provider is stays in the core.** The request, its messages and
  tools, the response, the events of a streamed answer, typed failures and
  the model metadata type are RoomKit's. A provider here implements RoomKit's
  provider trait in Rust and is a RoomKit `AIProvider` in Python. This
  repository defines none of it.
- **The core is tied to no vendor.** A vendor's code lives here, so that
  RoomKit's cores name none.
- **The host stays in control.** Endpoints, credentials, timeouts and limits
  are explicit host configuration. A provider writes no credential into a
  log, a `Debug` form or a result, and removes from an error's text a
  credential of 8 characters or more that a server sends back, as it is, as
  a URL writes it or as the error's own code writes it again; its README
  states the limits.

Section numbers in the code and its documentation (`RFC §6.7`) refer to the
[RoomKit RFC](https://github.com/roomkit-live/roomkit-specs).

## Layout

A provider has its crate in `crates/`, named for its vendor, with its own
README. The [provider catalogue](providers.md) lists them. These parts serve
every provider:

| Path | Contents |
| --- | --- |
| `crates/roomkit-providers-http` | Outbound URL validation (`validate_public_url`, and `validate_api_base_url` for the base URL a key rides to), and the HTTP support the providers share: bounded readers of server-sent events and of JSON lines, and the TLS configuration of their clients, which trusts the certificate authorities the environment or the system names |
| `crates/roomkit-providers-client` | The HTTP client a provider is built on, written once for every provider: a request and its tries, the proxies it reads from the environment, the bounds of an answer and of a stream, the base URLs refused when a provider is built, the one exit of failures, and, for a provider's tests, the replay of its recorded wire cases against a local fake |
| `crates/roomkit-providers-speech` | The incremental text and PCM helpers of the speech providers |
| `crates/roomkit-providers-ort` | The ONNX Runtime environment that the in-process models share |
| `bindings/python` | The native extension of the Python package (PyO3), a workspace of its own: the Rust workspace builds without a Python interpreter. One class holds any provider of the contract, and the entries Python calls are written once for every vendor (`src/vendor.rs`); `src/vendors` holds each provider's own part, its configuration and how it is built; an image provider is held and crossed by `src/image.rs`, its entries written once in `src/image_vendor.rs`; an email provider by `src/email.rs`, its entries in `src/email_vendor.rs` |
| `bindings/python-forms` | The JSON forms of RoomKit's Python models, read into and written from the types of RoomKit's Rust core: what crosses to Python, and what a recorded case holds. The conversion and nothing else |
| `python/roomkit_providers` | The Python package, by kind then by vendor: `roomkit_providers.llm` holds what every provider of a language model shares, a RoomKit `AIProvider` over a provider of the contract and what every configuration does, `roomkit_providers.llm.openai` holds `OpenAI` and `OpenAIConfig`, `roomkit_providers.llm.anthropic` holds `Anthropic` and `AnthropicConfig`, `roomkit_providers.llm.gemini` holds `Gemini` and `GeminiConfig`, `roomkit_providers.llm.mistral` holds `Mistral` and `MistralConfig`, `roomkit_providers.llm.ollama` holds `Ollama` and `OllamaConfig`, `roomkit_providers.llm.polargrid` holds `PolarGrid` and `PolarGridConfig`, `roomkit_providers.llm.vertex` holds `GeminiVertex` and `GeminiVertexConfig`, `roomkit_providers.llm.deepseek`, `.kimi`, `.minimax`, `.xai`, `.cerebras`, `.qwen`, `.meta`, `.muse_inference`, `.openrouter`, `.litellm`, `.vercel`, `.bedrock`, `.azure` and `.vllm` hold `DeepSeek`, `Kimi`, `MiniMax`, `XAI`, `Cerebras`, `Qwen`, `Meta`, `MuseInference`, `OpenRouter`, `LiteLLM`, `AzureAI`, `VLLM` and their configurations, a class statement each; `roomkit_providers.image` holds what every image provider shares, a RoomKit `ImageProvider` over an image provider of the contract, and `roomkit_providers.image.openai` and `.gemini` hold `OpenAIImage`, `GeminiImage` and their configurations; `roomkit_providers.email` holds what every email provider shares, a RoomKit `EmailProvider` over an email provider of the contract, and `roomkit_providers.email.sendgrid` and `.elasticemail` hold `SendGrid`, `ElasticEmail` and their configurations; `roomkit_providers.sms` holds what every SMS provider shares, a RoomKit `SMSProvider` over an SMS provider of the contract, the makers of a webhook's readers and `extract_sms_meta`, and `roomkit_providers.sms.twilio`, `.sinch`, `.telnyx` and `.voicemeup` hold `TwilioSMS`, `SinchSMS`, `TelnyxSMS`, `VoiceMeUpSMS`, their configurations and their webhook's readers; `roomkit_providers.rcs` holds what every RCS provider shares, a RoomKit `RCSProvider` over an RCS provider of the contract and the maker of a webhook's reader, and `roomkit_providers.rcs.twilio` and `.telnyx` hold `TwilioRCS`, `TelnyxRCS`, their configurations and their webhook's readers; `roomkit_providers.messenger` holds what every Messenger provider shares, a RoomKit `MessengerProvider` over a Messenger provider of the contract and the maker of a webhook's reader, and `roomkit_providers.messenger.facebook` holds `FacebookMessenger`, `MessengerConfig` and `parse_messenger_webhook`; `roomkit_providers.telegram` holds what every Telegram provider shares, a RoomKit `TelegramProvider` over a Telegram provider of the contract with the platform's API, the API alone (`Api`), the makers of its readers and their dataclasses, and `roomkit_providers.telegram.botapi` holds `TelegramBot`, `TelegramBotAPI`, `TelegramConfig` and the readers; `roomkit_providers.teams.botframework` holds `BotFrameworkTeams`, `TeamsConfig` and the readers of an activity; `roomkit_providers.http` holds what every HTTP webhook provider shares, a RoomKit `HTTPProvider` over an HTTP provider of the contract that builds what it posts as RoomKit's does (`build_payload`, `build_headers`) and the maker of a webhook's reader, and `roomkit_providers.http.webhook` holds `WebhookHTTP`, `HTTPProviderConfig` and `parse_http_webhook` |
| `tests/python` | The Python tests: what every provider shares, against a scripted provider of no vendor; the criterion that adding a provider changes none of it; the replay of each provider's recorded wire cases through its class; a RoomKit agent over each; cancellation, event loops and threads, the interpreter's exit; and the snapshot of the public API |
| `benchmarks/crossing.py` | What a turn costs through a provider of the package (`--provider openai` or `anthropic`), and through RoomKit's own Python provider where its SDK is installed |
| `benchmarks/footprint.py`, `benchmarks/fork_children.py` | The threads and the connections a busy provider holds, and how often a child forked under load hangs |

## Scripts

Most of them record what RoomKit's Python providers send and decide. The Rust
tests [replay these recordings](../CONTRIBUTING.md#fixtures-written-by-roomkits-python).

| Path | Contents |
| --- | --- |
| `scripts/check-python.py` | Builds a wheel and a source distribution, installs each beside RoomKit and runs the Python tests and the examples on it (`scripts/artifact_files.py` holds what a distribution may contain, `scripts/native-notices.py` the notices of the extension's dependencies, `scripts/api-snapshot.py` rewrites the API snapshot, `scripts/roomkit_env.py` names the RoomKit of the environment) |
| `scripts/no-network.sh` | Runs a command where no network is reachable but loopback, without the proxy and certificate variables of the machine: the tests, the examples and the benches go through it. Where the machine lets a user make no such place, it runs nothing and fails, unless `ROOMKIT_PROVIDERS_ALLOW_NETWORK=1` is set (`scripts/no-network-test.sh` checks it) |
| `scripts/generate_python_forms.py` | Writes what RoomKit's Python gives, which the contract's tests compare with: the JSON forms of its models and the decisions of its call rules |
| `scripts/generate_python_public_urls.py` | Writes what RoomKit's Python `validate_public_url` decides of a table of URLs, which the HTTP crate's tests replay |
| `scripts/generate_python_api_base_urls.py` | Writes what RoomKit's Python `validate_api_base_url` decides of a table of base URLs, which the HTTP crate's tests replay |
| `scripts/generate_sendgrid_email_cases.py`, `scripts/generate_elasticemail_email_cases.py` | Run RoomKit's Python SendGrid and Elastic Email providers against a fake endpoint and write what each sends, gives and measures, case by case (`scripts/sendgrid_email_cases.py` and `scripts/elasticemail_email_cases.py` hold the cases) |
| `scripts/generate_twilio_sms_cases.py`, `scripts/generate_sinch_sms_cases.py`, `scripts/generate_telnyx_sms_cases.py`, `scripts/generate_voicemeup_sms_cases.py` | Run RoomKit's Python Twilio, Sinch, Telnyx and VoiceMeUp SMS providers and write three fixtures each: what each sends, gives and measures against a fake endpoint, what its signature check decides, and what its webhook parser and the readers of `WebhookMeta` make of a payload (`scripts/<vendor>_sms_cases.py`, `<vendor>_sms_signature_cases.py` and `<vendor>_sms_inbound_cases.py` hold the cases, `scripts/sms_capture.py` what the four share) |
| `scripts/generate_messenger_cases.py` | Runs RoomKit's Python Facebook Messenger provider and writes three fixtures: what it sends, gives and measures against a fake of the Send API, what its signature check decides, and what `parse_messenger_webhook` makes of a payload (`scripts/messenger_cases.py`, `messenger_signature_cases.py` and `messenger_inbound_cases.py` hold the cases) |
| `scripts/generate_webhook_cases.py` | Runs RoomKit's Python webhook provider and writes two fixtures: what it sends, gives and measures against a fake of the webhook, its URL's name resolved from a table it carries, and what `parse_http_webhook` makes of a payload (`scripts/webhook_cases.py` and `webhook_inbound_cases.py` hold the cases) |
| `scripts/generate_telegram_cases.py` | Runs RoomKit's Python Telegram provider and writes four fixtures: what each call (a send, a Bot API method) sends, gives and measures against a fake of the Bot API, what its secret-token check decides, what its webhook reader and its other readers make of a payload. `scripts/generate_telegram_render_cases.py` writes what telegramify-markdown makes of a corpus of Markdown texts (`telegram_render_cases.py`); `scripts/generate_telegram_tables.py` writes the LaTeX, media type and case-folding tables the crate ports from Python. |
| `scripts/generate_teams_cases.py` | Runs RoomKit's Python Microsoft Teams provider and writes four fixtures: what its configuration keeps or refuses (`teams_config_cases.py`), what `verify_signature` decides of a request and which of Microsoft's documents it fetches, served by the case at its instant (`teams_signature_cases.py`), what its readers make of an activity (`teams_inbound_cases.py`), and what each call that reaches Microsoft (a send, a conversation created, the roster read, a conversation kept) asks Entra and the connector, waits and gives, against a fake put where urllib3 makes a request (`teams_send_cases.py`). |
| `scripts/generate_twilio_rcs_cases.py`, `scripts/generate_telnyx_rcs_cases.py` | Run RoomKit's Python Twilio and Telnyx RCS providers and write three fixtures each: what each sends, gives and measures against a fake endpoint (and what Telnyx's `check_capability` asks and answers), what its signature check decides, on the SMS providers' signature cases, and what its webhook parser makes of a payload (`scripts/<vendor>_rcs_cases.py` and `<vendor>_rcs_inbound_cases.py` hold the cases, `scripts/rcs_capture.py` what the two share) |
| `scripts/generate_python_proxy_cases.py` | Writes which proxy the client of RoomKit's Python providers takes for a table of environments, which the client crate's tests replay |
| `scripts/generate_openai_config_forms.py` | Writes the JSON forms of RoomKit's Python `OpenAIConfig`, which the OpenAI crate's tests compare with |
| `scripts/generate_openai_chat_cases.py` | Runs RoomKit's Python OpenAI provider against a fake endpoint and writes what it sends and reads, case by case (`scripts/openai_chat_cases.py` holds the cases) |
| `scripts/generate_anthropic_config_forms.py` | Writes the JSON forms of RoomKit's Python `AnthropicConfig`, which the Anthropic crate's tests compare with |
| `scripts/generate_anthropic_messages_cases.py` | Runs RoomKit's Python Anthropic provider against a fake endpoint and writes what it sends and reads, case by case (`scripts/anthropic_messages_cases.py` holds the cases) |
| `scripts/wire_capture.py` | What the scripts that capture a provider's wire cases share: what a case is, how the fake answers, how an exchange, an outcome and a failure are written, and the send of an email, an SMS, an RCS or a Messenger provider, and an RCS provider's check of a number |
| `scripts/generate_printable_ranges.py` | Writes the table of the characters Python's `repr` writes as they are |
| `scripts/generate_outside_text_tables.py` | Writes the tables the contract reads a text from outside with: what each character reads as in a tag, the classes of characters, and canonical composition |
| `scripts/generate_python_outside_text.py` | Writes what RoomKit's Python `fence` and `identifier` make of a table of texts and names, which the contract's tests compare with |
| `scripts/unicode_notice.py` | The notice of the Unicode License V3, which the scripts that read Python's Unicode data write as their crate's `LICENSE-UNICODE` |
