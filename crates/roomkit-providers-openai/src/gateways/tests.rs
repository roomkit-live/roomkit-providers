use roomkit_ai::{AiContext, AiMessage, AiProvider, AiRole};
use serde_json::json;

use super::*;

const KEY: &str = "placeholder-not-a-key";
const GLOBAL: &str = "global.amazon.ergo-1.0";
const VERCEL: &str = "amazon/ergo-1.0";

#[test]
fn vercel_limits_inference_to_bedrock_and_preserves_other_options() {
    let mut config = VercelConfig::new(KEY, VERCEL);
    config.only = Some(vec!["bedrock".into()]);
    config.chat.extra_body = Some(Map::from_iter([(
        "providerOptions".into(),
        json!({
            "gateway":{"tags":["test"]}, "other":{"setting":true}
        }),
    )]));
    let mut provider = Vercel::new(config).unwrap();
    assert_eq!(provider.name(), "vercel");
    assert!(!provider.supports_vision());
    let inner = provider.openai_mut();
    assert_eq!(
        inner.endpoint().as_str(),
        "https://ai-gateway.vercel.sh/v1/chat/completions"
    );
    let context = AiContext {
        messages: vec![AiMessage::new(AiRole::User, "Hi")],
        ..AiContext::default()
    };
    let body = inner.asked().body(&context, false).unwrap();
    assert_eq!(
        body["providerOptions"],
        json!({
            "gateway":{"tags":["test"],"only":["bedrock"]}, "other":{"setting":true}
        })
    );
    assert_eq!(body["max_completion_tokens"], 8192);
    assert!(!body.contains_key("temperature"));
}

#[test]
fn bedrock_keeps_the_inference_profile_separate_from_the_source_region() {
    let mut provider = Bedrock::new(BedrockConfig::new(KEY, "us-west-2", GLOBAL)).unwrap();
    assert_eq!(provider.name(), "bedrock");
    assert_eq!(provider.model_name(), GLOBAL);
    assert_eq!(provider.context_window(), Some(1_048_576));
    let inner = provider.openai_mut();
    assert_eq!(
        inner.endpoint().as_str(),
        "https://bedrock-runtime.us-west-2.amazonaws.com/openai/v1/chat/completions"
    );
    assert_eq!(inner.headers["authorization"], format!("Bearer {KEY}"));
    let context = AiContext {
        messages: vec![AiMessage::new(AiRole::User, "Hi")],
        reasoning_effort: Some("minimal".into()),
        ..AiContext::default()
    };
    let body = inner.asked().body(&context, true).unwrap();
    assert_eq!(body["reasoning_effort"], "low");
    assert_eq!(body["model"], GLOBAL);
    assert!(!body.contains_key("providerOptions"));
}

#[test]
fn bad_regions_profiles_and_routing_fail_before_a_call() {
    for region in [
        "",
        "not.a.region",
        "us-east-1@example.org/",
        "us-east-1/path",
    ] {
        assert!(Bedrock::new(BedrockConfig::new(KEY, region, GLOBAL)).is_err());
    }
    assert!(Bedrock::new(BedrockConfig::new(KEY, "us-west-2", "amazon.ergo-1.0")).is_err());
    let mut config = VercelConfig::new(KEY, VERCEL);
    config.only = Some(vec![]);
    assert!(Vercel::new(config).is_err());
}

#[test]
fn gateway_configs_are_flat_on_the_wire_and_mask_credentials() {
    let value = json!({"model":GLOBAL,"region":"us-east-1","api_key":KEY});
    let config: BedrockConfig = serde_json::from_value(value).unwrap();
    assert_eq!(config.chat.max_tokens, Some(8192));
    assert!(!format!("{config:?}").contains(KEY));
    let form = serde_json::to_value(config).unwrap();
    assert_eq!(form["api_key"], "**********");
    assert_eq!(form["region"], "us-east-1");
    assert_eq!(form["model"], GLOBAL);
    let value =
        json!({"model":VERCEL,"api_key":KEY,"max_tokens":null,"use_max_completion_tokens":false});
    let config: VercelConfig = serde_json::from_value(value).unwrap();
    assert_eq!(config.chat.max_tokens, None);
    assert_eq!(config.chat.use_max_completion_tokens, Some(false));
}

#[test]
fn routing_never_overwrites_a_second_allowlist() {
    let mut config = VercelConfig::new(KEY, VERCEL);
    config.chat.extra_body = Some(Map::from_iter([(
        "providerOptions".into(),
        json!({"gateway":{"only":["another"]}}),
    )]));
    config.only = Some(vec!["bedrock".into()]);
    let error = Vercel::new(config).unwrap_err();
    assert!(error.to_string().contains("duplicate routing option"));
    assert!(!error.to_string().contains(KEY));
}

#[test]
fn an_unknown_model_uses_its_own_id_and_the_configured_chat_settings() {
    for model in ["other/text", "provider.model-v1:0"] {
        let mut config = VercelConfig::new(KEY, model);
        config.chat.reasoning_effort = Some("medium".into());
        let mut provider = Vercel::new(config).unwrap();
        let inner = provider.openai_mut();
        let context = AiContext {
            messages: vec![AiMessage::new(AiRole::User, "Hi")],
            ..AiContext::default()
        };
        let body = inner.asked().body(&context, false).unwrap();
        assert_eq!(body["model"], model);
        assert_eq!(body["reasoning_effort"], "medium");
        assert_eq!(body["max_tokens"], 1024);
        assert!(!body.contains_key("providerOptions"));
    }
}
