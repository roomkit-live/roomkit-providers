//! Keep authentication separate from the client data passed to the agent.
#![expect(
    clippy::indexing_slicing,
    reason = "JSON reads return null for missing keys and writes target locally constructed objects"
)]
use super::{ElevenLabsRealtimeConfig as Config, Result, VoiceInfo};
use futures_util::StreamExt;
use roomkit_providers_client::realtime::{PreparedSocket, dial_with_header, send, websocket_url};
use roomkit_realtime::ConnectOptions;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

pub(super) fn settings(o: &ConnectOptions) -> Result<Value> {
    let pc = json!(o.provider_config);
    let mut agent = json!({});
    if let Some(prompt) = o.system_prompt.as_ref().filter(|p| !p.is_empty()) {
        agent["prompt"] = json!({"prompt":prompt});
    }
    for key in ["language", "first_message"] {
        if !pc[key].is_null() {
            agent[key] = pc[key].clone();
        }
    }
    let mut tts = json!({});
    if let Some(voice) = &o.voice {
        tts["voice_id"] = json!(voice);
    }
    if !pc["speed"].is_null() {
        let speed = pc["speed"]
            .as_f64()
            .ok_or("ElevenLabs speed must be numeric")?;
        tts["speed"] = speed.clamp(0.7, 1.2).into();
    }
    let mut overrides = json!({});
    if agent != json!({}) {
        overrides["agent"] = agent;
    }
    if tts != json!({}) {
        overrides["tts"] = tts;
    }
    let mut setup = json!({"type":"conversation_initiation_client_data","conversation_config_override":overrides});
    if let Some(t) = o.temperature {
        setup["custom_llm_extra_body"] = json!({"temperature":t});
    }
    if !pc["dynamic_variables"].is_null() {
        setup["dynamic_variables"] = pc["dynamic_variables"].clone();
    }
    Ok(setup)
}

async fn get(c: &Config, path: &str) -> Result<Value> {
    let mut endpoint = websocket_url(&c.base_url, "ElevenLabs")?.join(path)?;
    let local = endpoint.scheme() == "ws";
    endpoint
        .set_scheme(if local { "http" } else { "https" })
        .map_err(|()| "invalid ElevenLabs endpoint")?;
    let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
    let mut client = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if local {
        client = client.no_proxy();
    }
    if path.ends_with("get-signed-url") {
        endpoint
            .query_pairs_mut()
            .append_pair("agent_id", &c.agent_id);
    }
    let req = client
        .build()?
        .get(endpoint)
        .header("xi-api-key", super::super::key_header(&c.api_key)?);
    let response = req.send().await.map_err(reqwest::Error::without_url)?;
    if !response.status().is_success() {
        return Err(format!("ElevenLabs HTTP {}", response.status()).into());
    }
    Ok(response.json().await.map_err(reqwest::Error::without_url)?)
}

pub(super) async fn voices(c: &Config) -> Result<Vec<VoiceInfo>> {
    let data = get(c, "/v1/voices").await?;
    let catalog = super::super::catalog::voices();
    let mut voices = vec![];
    for item in data["voices"]
        .as_array()
        .ok_or("Invalid ElevenLabs voice list")?
    {
        if item["voice_id"].as_str().is_none_or(str::is_empty) {
            continue;
        }
        let mut voice = super::super::voices::voice_info(item)?;
        if let Some(name) = &mut voice.name
            && let Some((first, _)) = name.split_once(" - ")
        {
            *name = first.into();
        }
        if let Some(old) = catalog.iter().find(|v| v.id == voice.id) {
            voice.name = voice.name.or_else(|| old.name.clone());
            voice.gender = voice.gender.or_else(|| old.gender.clone());
            voice.language = voice.language.or_else(|| old.language.clone());
            voice.description = voice.description.or_else(|| old.description.clone());
        }
        voices.push(voice);
    }
    Ok(voices)
}

pub(super) async fn open(c: Arc<Config>, setup: Value) -> Result<(PreparedSocket, Option<String>)> {
    let base = websocket_url(&c.base_url, "ElevenLabs")?;
    let mut endpoint = base.join("/v1/convai/conversation")?;
    let header = if c.requires_auth {
        let reply = get(&c, "/v1/convai/conversation/get-signed-url").await?;
        endpoint = websocket_url(
            reply["signed_url"]
                .as_str()
                .ok_or("Missing ElevenLabs signed URL")?,
            "ElevenLabs",
        )?;
        if base.scheme() == "wss" && endpoint.scheme() != "wss" {
            return Err("Insecure ElevenLabs signed URL".into());
        }
        None
    } else {
        endpoint
            .query_pairs_mut()
            .append_pair("agent_id", &c.agent_id);
        Some(("xi-api-key", c.api_key.as_str()))
    };
    let mut io =
        PreparedSocket::new(dial_with_header(endpoint.as_str(), header, "ElevenLabs").await?);
    send(&mut io.socket, &setup).await?;
    let id = timeout(Duration::from_secs(30), metadata(&mut io)).await??;
    Ok((io, Some(id)))
}

async fn metadata(io: &mut PreparedSocket) -> Result<String> {
    while let Some(frame) = io.socket.next().await.transpose()? {
        if frame.is_close() {
            break;
        }
        if let Message::Text(raw) = &frame {
            let v: Value = serde_json::from_str(raw)?;
            match v["type"].as_str() {
                Some("conversation_initiation_metadata") => {
                    let meta = &v["conversation_initiation_metadata_event"];
                    for field in ["user_input_audio_format", "agent_output_audio_format"] {
                        if !meta[field].is_null() && meta[field] != "pcm_16000" {
                            return Err("ElevenLabs agent must use pcm_16000".into());
                        }
                    }
                    return Ok(meta["conversation_id"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .ok_or("Missing ElevenLabs conversation id")?
                        .into());
                }
                Some("ping") => {
                    send(
                        &mut io.socket,
                        &json!({"type":"pong","event_id":v["ping_event"]["event_id"]}),
                    )
                    .await?;
                    continue;
                }
                Some("error") => return Err("ElevenLabs refused the conversation".into()),
                _ => {}
            }
        }
        io.defer(frame)?;
    }
    Err("ElevenLabs closed before conversation setup".into())
}
