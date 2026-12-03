//! Order tracking for the local GPT-Live conversation.
use roomkit::{ChannelError, model::Metadata};
use roomkit_ai::{SkillRegistry, ToolError, ToolHandler, ToolResult};
use roomkit_realtime::RealtimeVoiceChannelOptions;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

const TOOL: &str = "get_order_status";

pub(super) fn configure(options: &mut RealtimeVoiceChannelOptions) -> Result<(), ChannelError> {
    let skills = SkillRegistry::default();
    // A standalone copy ships its skill beside the executable. Cargo runs use the source tree.
    let bundled = std::env::current_exe()?
        .with_file_name("skills")
        .join("order-status");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("gpt_live/skills/order-status");
    skills.register(if bundled.is_dir() { bundled } else { source })?;
    options.skills = Some(Arc::new(skills));
    options.tools = Some(vec![json!({
        "name": TOOL,
        "description": "Look up the current status of a demo order using the number supplied by the caller.",
        "parameters": {
            "type": "object",
            "properties": {"order_number": {"type": "string", "pattern": "^[0-9]{4}$", "description": "Exactly four digits, including any leading zeros."}},
            "required": ["order_number"],
            "additionalProperties": false
        }
    })]);
    options.tool_handler = Some(ToolHandler::new(|name, args| async move {
        if name != TOOL {
            return Err(ToolError::unserved(name));
        }
        lookup(&args)
    }));
    Ok(())
}

fn lookup(args: &Metadata) -> Result<ToolResult, ToolError> {
    let number = args
        .get("order_number")
        .and_then(Value::as_str)
        .filter(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| {
            ToolError::Refused("Ask the caller for a four-digit order number.".to_owned())
        })?;
    let status = match number {
        "1042" => "shipped",
        "0073" => "processing",
        _ => "not_found",
    };
    println!("{TOOL}({number}) -> {status}");
    Ok(ToolResult::Json(
        json!({"order_number": number, "status": status}),
    ))
}

#[cfg(test)]
#[path = "orders_tests.rs"]
mod tests;
