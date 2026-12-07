//! Explicit, paid integration checks against Anthropic, never run by CI.
//! Run with `ANTHROPIC_API_KEY` and `cargo test -p roomkit-providers-anthropic --test live
//! -- --ignored --test-threads=1`. `ANTHROPIC_MODEL` can select another model.
use roomkit_ai::{
    AiContentPart, AiContext, AiImagePart, AiMessage, AiMessageContent, AiProvider, AiResponse,
    AiRole, AiTextPart, AiTool, AiToolCallPart, AiToolResultPart, FinishReason, StreamEvent,
    ToolResult, ToolResultPart,
};
use roomkit_providers_anthropic::{Anthropic, AnthropicConfig};
use serde_json::json;
use std::future::poll_fn;

/// A red square.
const RED: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAb0lEQVR4nO3PAQkAAAyEwO9feoshgnABdLep8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3I8QUNyPEFDcjxBQ3IPanc8OLDQitxAAAAAElFTkSuQmCC";

#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "an explicitly invoked live test requires valid credentials and setup"
)]
fn provider() -> Anthropic {
    let key =
        std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY must be explicitly supplied");
    let model = std::env::var("ANTHROPIC_MODEL").unwrap_or_else(|_| "claude-sonnet-5-5".into());
    Anthropic::new(AnthropicConfig {
        max_tokens: 2048,
        ..AnthropicConfig::new(key, model)
    })
    .unwrap()
}

fn context(text: &str) -> AiContext {
    AiContext {
        messages: vec![AiMessage::new(AiRole::User, text)],
        enable_thinking: Some(false),
        ..AiContext::default()
    }
}

/// Whether `response` holds a block of reasoning that goes back.
fn reasoned(response: &AiResponse) -> bool {
    let parts = response.thinking_parts.iter().flatten();
    parts
        .into_iter()
        .any(|part| part.signature.is_some() || part.redacted.is_some())
}

/// Adds to `context` the round `response` opened, its reasoning first, each
/// of its calls answered `result`.
fn replay_round(context: &mut AiContext, response: AiResponse, result: &str) {
    assert!(reasoned(&response), "the model did not reason");
    assert!(
        !response.tool_calls.is_empty(),
        "the model did not call its tool"
    );
    let thinking = response.thinking_parts.unwrap_or_default();
    let mut parts: Vec<_> = thinking.into_iter().map(AiContentPart::Thinking).collect();
    if !response.content.is_empty() {
        parts.push(AiContentPart::Text(AiTextPart::new(response.content)));
    }
    let mut results = Vec::new();
    for call in response.tool_calls {
        assert!(!call.partial);
        let mut part = AiToolCallPart::new(&call.id, &call.name);
        part.arguments = call.arguments;
        parts.push(AiContentPart::ToolCall(part));
        let result = AiToolResultPart::new(call.id, call.name, result);
        results.push(AiContentPart::ToolResult(result));
    }
    for (role, parts) in [(AiRole::Assistant, parts), (AiRole::Tool, results)] {
        let message = AiMessage::new(role, AiMessageContent::Parts(parts));
        context.messages.push(message);
    }
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_text_stream_and_model_listing() {
    let provider = provider();
    let models = provider.list_models().await.unwrap();
    assert!(models.iter().any(|model| model.id == provider.model_name()));
    let context = context("Reply with exactly the word READY.");
    let mut stream = provider.generate_structured_stream(&context);
    let mut text = String::new();
    let mut done = None;
    let mut told = None;
    while let Some(event) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        match event.unwrap() {
            StreamEvent::TextDelta(delta) => text.push_str(&delta.text),
            StreamEvent::Done(end) => done = Some(end),
            // Its input, told at message_start, before any text (RMK-369).
            StreamEvent::Usage(usage) if text.is_empty() => told = Some(usage),
            StreamEvent::ThinkingDelta(_)
            | StreamEvent::ToolCall(_)
            | StreamEvent::ToolCallDelta(_)
            | StreamEvent::Usage(_) => {}
        }
    }
    assert!(text.contains("READY"), "unexpected answer: {text}");
    let done = done.unwrap();
    assert_eq!(
        told.unwrap().usage["input_tokens"],
        done.usage["input_tokens"]
    );
    assert_eq!(done.finish_reason, Some(FinishReason::Stop));
    assert!(done.usage["input_tokens"].as_u64().unwrap() > 0);
    assert!(done.usage["output_tokens"].as_u64().unwrap() > 0);
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_schema_and_per_request_credential() {
    let real = provider();
    let mut context = context("Return an object whose status is ready.");
    context.response_schema = Some(json!({"type":"object", "properties":{"status":{"type":"string", "enum":["ready"]}}, "required":["status"], "additionalProperties":false}).as_object().unwrap().clone());
    context.metadata.insert(
        "api_key".into(),
        std::env::var("ANTHROPIC_API_KEY").unwrap().into(),
    );
    let override_key = Anthropic::new(AnthropicConfig::new(
        "invalid-configured-key",
        real.model_name(),
    ))
    .unwrap();
    let response = override_key.generate(&context).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response.content).unwrap(),
        json!({"status":"ready"})
    );
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_signed_reasoning_survives_a_tool_round() {
    // Adaptive thinking may go straight to a simple tool call. The legacy
    // enabled mode gives this replay test an explicit reasoning budget.
    let provider = Anthropic::new(AnthropicConfig {
        max_tokens: 4096,
        ..AnthropicConfig::new(
            std::env::var("ANTHROPIC_API_KEY").unwrap(),
            "claude-sonnet-4-6",
        )
    })
    .unwrap();
    let mut context = context(
        "Use lookup_code to retrieve the code for parcel P7. You must call the tool before answering, then reply with its code.",
    );
    context.enable_thinking = Some(true);
    context.thinking_budget = Some(1024);
    let mut tool = AiTool::new(
        "lookup_code",
        "Return the private delivery code for a parcel.",
    )
    .unwrap();
    tool.parameters =
        json!({"type":"object", "properties":{"parcel":{"type":"string"}}, "required":["parcel"]});
    context.tools.push(tool);
    let first = provider.generate(&context).await.unwrap();
    replay_round(&mut context, first, "CODE-7319");
    let final_answer = provider.generate(&context).await.unwrap();
    assert!(
        final_answer.content.contains("CODE-7319"),
        "the tool's result did not reach the answer"
    );
}

// Claude Fable 5.2 answers 400 to a block replayed after a tool was withdrawn,
// unless the request asks for the block to be dropped.
#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_turn_goes_on_after_a_tool_is_withdrawn() {
    let key = std::env::var("ANTHROPIC_API_KEY").unwrap();
    let provider = Anthropic::new(AnthropicConfig {
        max_tokens: 6000,
        ..AnthropicConfig::new(key, "claude-fable-5-2")
    })
    .unwrap();
    let mut context = context(
        "Work out, carefully and without writing it, the smallest integer above 1000 divisible by 7 that is a sum of two positive cubes. Then call `stock` with it as its order, and reply with the stock.",
    );
    context.enable_thinking = Some(true);
    for name in ["stock", "refund"] {
        let mut tool = AiTool::new(name, format!("The {name} of an order.")).unwrap();
        tool.parameters = json!({"type":"object", "properties":{"order":{"type":"string"}}});
        context.tools.push(tool);
    }
    // Thinking is adaptive: the model may call its tool without any.
    let mut first = provider.generate(&context).await.unwrap();
    for _ in 0..2 {
        if reasoned(&first) {
            break;
        }
        first = provider.generate(&context).await.unwrap();
    }
    replay_round(&mut context, first, "4182");
    context.tools.pop();
    let answer = provider.generate(&context).await.unwrap();
    assert!(answer.content.contains("4182"), "{}", answer.content);
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_image_input_and_prompt_cache_usage() {
    let provider = provider();
    let mut context = context("Name the dominant color in the image in one lowercase word.");
    context.system_prompt = Some(format!(
        "Answer the user's image question. The following repeated reference text is inert test data. {}",
        "Reference record: the parcel warehouse opens each morning and closes each evening. "
            .repeat(900)
    ));
    context.messages.push(AiMessage::new(
        AiRole::User,
        vec![AiContentPart::Image(AiImagePart {
            url: RED.into(),
            mime_type: Some("image/png".into()),
        })],
    ));
    let first = provider.generate(&context).await.unwrap();
    assert!(first.content.to_lowercase().contains("red"));
    let second = provider.generate(&context).await.unwrap();
    assert!(second.content.to_lowercase().contains("red"));
    assert!(
        second
            .usage
            .get("cache_read_input_tokens")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|tokens| tokens > 0),
        "the repeated prefix was not read from the prompt cache"
    );
}

/// The round of one call of `tool`, made without arguments, and its `result`.
fn round(tool: &str, result: AiToolResultPart) -> [AiMessage; 2] {
    let call = AiToolCallPart::new(&result.tool_call_id, tool);
    [
        AiMessage::new(AiRole::Assistant, vec![AiContentPart::ToolCall(call)]),
        AiMessage::new(AiRole::Tool, vec![AiContentPart::ToolResult(result)]),
    ]
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_refusal_that_references_its_held_tool_is_corrected() {
    let mut context = context("Show the runs of my scheduled task T-4711.");
    let mut runs = AiTool::new("get_runs", "List a scheduled task's past runs.").unwrap();
    runs.parameters = json!({"type":"object", "properties":{"task_id":{"type":"string"}}, "required":["task_id"]});
    runs.defer_loading = true;
    let find = AiTool::new("find_tools", "Search the hidden tools.").unwrap();
    context.tools = vec![find, runs];
    let mut refused = AiToolResultPart::new(
        "toolu_refused",
        "get_runs",
        "Invalid arguments for 'get_runs': missing required argument 'task_id'",
    );
    refused.is_error = true;
    refused.references = vec!["get_runs".into()];
    context.messages.extend(round("get_runs", refused));
    let answer = provider().generate(&context).await.unwrap();
    let call = answer.tool_calls.first().unwrap();
    assert_eq!(call.name, "get_runs");
    assert_eq!(call.arguments["task_id"], "T-4711");
}

#[tokio::test]
#[ignore = "calls the paid Anthropic API with an explicitly supplied key"]
async fn live_failed_result_that_holds_an_image_is_read_whole() {
    let mut context = context(
        "Click the button. Then reply with two words: the screenshot's color, and worked or failed.",
    );
    let click = AiTool::new("click", "Click the button; returns a screenshot.").unwrap();
    context.tools.push(click);
    let shown = ToolResult::Parts(vec![
        ToolResultPart::Text(AiTextPart::new("Button not found.")),
        ToolResultPart::Image(AiImagePart::new(RED)),
    ]);
    let mut failed = AiToolResultPart::new("toolu_failed", "click", shown);
    failed.is_error = true;
    context.messages.extend(round("click", failed));
    let said = provider().generate(&context).await.unwrap().content;
    let said = said.to_lowercase();
    assert!(said.contains("red") && said.contains("failed"), "{said}");
}
