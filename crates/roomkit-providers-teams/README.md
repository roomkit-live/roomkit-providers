# roomkit-providers-teams

The Microsoft Teams provider of RoomKit Providers: RoomKit's Python
`BotFrameworkTeamsProvider` in Rust, without botbuilder. It checks the
token on a Bot Framework request, keeps the conversations it can send to,
sends a room's message to one, starts a conversation, and reads a roster.

```rust,no_run
use roomkit_providers_teams::{BotFrameworkTeams, BotFrameworkTeamsOptions, TeamsConfig};

let config = TeamsConfig {
    app_password: Some("client-secret".to_owned()),
    ..TeamsConfig::new("bot-app-id")
};
let provider = BotFrameworkTeams::new(config, BotFrameworkTeamsOptions::default())?;

// A request's token first: it may fetch Microsoft's keys, and blocks while
// it does (an asynchronous caller runs it in `spawn_blocking`).
let (body, authorization) = (br#"{"type": "message"}"#, "Bearer eyJ...");
let trusted = provider.verify_signature(body, authorization);
# Ok::<(), roomkit_ai::ProviderError>(())
```

- `verify_signature` gives the verdict of botbuilder's adapter: a
  channel's token must name the body's `serviceUrl`; Microsoft's keys are
  kept a day.
- `save_conversation_reference` keeps what botbuilder keeps of an
  activity, in the store `BotFrameworkTeamsOptions` gives, an in-memory
  one unless given (`ConversationReferenceStore`).
- A send is posted where botbuilder posts it, a thread's reply to the
  thread's first message, tried again as urllib3 tries it under msrest's
  policy; a refusal is a failed result in msrest's words.
- `create_personal_conversation`, `create_channel_conversation`,
  `get_member` and `list_members` start a conversation and read a roster
  as Python's provider does.
- The bot's token is roomkit-auth's `MicrosoftEntra`: a client secret or a
  certificate, asked as MSAL asks it.
- It is the core's `TeamsProvider` (`roomkit::providers::teams`): a Teams
  channel (`roomkit::teams_channel`) sends through it.

The crate's tests replay the cases captured on RoomKit's Python provider
(`tests/fixtures/python_teams*cases.json`, written by
`scripts/generate_teams_cases.py`).
