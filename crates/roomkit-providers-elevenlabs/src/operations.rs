//! Explicit agent settings and asynchronous voice design and localization jobs.
use super::{ChannelError, ElevenLabsTtsProvider, key_header, success};
use reqwest::{Method, Url, multipart::Form};
use serde_json::{Value, json};

/// One explicit ElevenLabs request. Job submission returns immediately with an ID.
/// The service charges separately for media generation and agent voice checks.
#[derive(serde::Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum ElevenLabsOperation {
    /// Change only the named human/synthetic checks on an existing agent.
    VoiceChecks {
        /// Target agent.
        agent_id: String,
        /// Flag synthetic callers when true. None leaves this setting untouched.
        synthetic_voice: Option<bool>,
        /// Flag human callers when true. None leaves this setting untouched.
        human_voice: Option<bool>,
    },
    /// Generate voice previews with Voice Design v4.
    Design {
        /// Text describing the intended voice.
        description: String,
        /// A sample to speak, or None for an automatically generated sample.
        text: Option<String>,
    },
    /// Save a chosen voice preview to the account.
    SaveVoice {
        /// Preview identifier.
        generated_voice_id: String,
        /// Display name.
        name: String,
        /// Description used for design.
        description: String,
    },
    /// Create a Dubbing v2.5 project and queue a language target.
    Dub {
        /// HTTPS address of the source recording.
        source_url: String,
        /// BCP-47 target.
        target_language: String,
    },
    /// Read a project, or one language's status and media outputs.
    DubbingStatus {
        /// Identifier from project creation.
        project_id: String,
        /// One of the project's language IDs.
        language_id: Option<String>,
    },
    /// Queue a Lipsync job with existing media.
    Lipsync {
        /// Original video on HTTPS.
        video_url: String,
        /// Audio track on HTTPS.
        audio_url: String,
    },
    /// Read the job status and output URLs.
    LipsyncStatus {
        /// Job identifier from the submission response.
        lipsync_id: String,
    },
}

impl std::fmt::Debug for ElevenLabsOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ElevenLabsOperation(..)")
    }
}
type Result<T> = std::result::Result<T, ChannelError>;

fn id(s: &str) -> Result<&str> {
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("invalid ElevenLabs identifier".into());
    }
    Ok(s)
}
fn source(s: String) -> Result<String> {
    let url = Url::parse(&s)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("provide an HTTPS media URL without user information".into());
    }
    Ok(s)
}
fn checks(synthetic: Option<bool>, human: Option<bool>) -> Result<Value> {
    if synthetic.is_none() && human.is_none() {
        return Err("choose a voice check to update".into());
    }
    let mut fields = serde_json::Map::new();
    fields.insert("version".into(), json!("1"));
    for (name, setting) in [("synthetic_voice", synthetic), ("human_voice", human)] {
        if let Some(enabled) = setting {
            fields.insert(name.into(), json!({"is_enabled":enabled}));
        }
    }
    Ok(json!({"platform_settings":{"guardrails":fields}}))
}

impl ElevenLabsTtsProvider {
    /// Perform one explicit, non-retried operation and return the service's JSON result.
    /// # Errors
    /// Invalid input, missing credentials, transport or service rejection.
    pub async fn execute(&self, op: ElevenLabsOperation) -> Result<Value> {
        use ElevenLabsOperation as Op;
        let client = self.client().await?;
        let request = |method, path: &str| -> Result<reqwest::RequestBuilder> {
            Ok(client
                .request(method, self.base.join(path)?)
                .header("xi-api-key", key_header(&self.config.api_key)?))
        };
        let req = match op {
            Op::VoiceChecks {
                agent_id,
                synthetic_voice,
                human_voice,
            } => {
                let path = format!("convai/agents/{}", id(&agent_id)?);
                request(Method::PATCH, &path)?.json(&checks(synthetic_voice, human_voice)?)
            }
            Op::Design { description, text } => {
                if !(20..=1000).contains(&description.chars().count())
                    || text
                        .as_ref()
                        .is_some_and(|t| !(100..=1000).contains(&t.chars().count()))
                {
                    return Err("expected a 20–1000 character description and optional 100–1000 character sample".into());
                }
                let mut body = json!({
                    "model_id": "eleven_ttv_v4",
                    "voice_description": description,
                    "auto_generate_text": text.is_none(),
                });
                if let (Some(text), Some(fields)) = (text, body.as_object_mut()) {
                    fields.insert("text".into(), json!(text));
                }
                request(Method::POST, "text-to-voice/design")?.json(&body)
            }
            Op::SaveVoice {
                generated_voice_id,
                name,
                description,
            } => request(Method::POST, "text-to-voice")?.json(&json!({
                "voice_name": name,
                "voice_description": description,
                "generated_voice_id": generated_voice_id,
            })),
            Op::Dub {
                source_url,
                target_language,
            } => {
                if target_language.trim().is_empty() {
                    return Err("missing dubbing target language".into());
                }
                let form = Form::new()
                    .text("source_url", source(source_url)?)
                    .text("target_language", target_language)
                    .text("model_id", "dubbing_v2.5");
                request(Method::POST, "dubbing/project")?.multipart(form)
            }
            Op::DubbingStatus {
                project_id,
                language_id,
            } => {
                let mut path = format!("dubbing/project/{}", id(&project_id)?);
                if let Some(lang) = language_id {
                    path.push_str("/language/");
                    path.push_str(id(&lang)?);
                }
                request(Method::GET, &path)?
            }
            Op::Lipsync {
                video_url,
                audio_url,
            } => {
                let form = Form::new()
                    .text("video_url", source(video_url)?)
                    .text("audio_url", source(audio_url)?)
                    .text("model_id", "eleven_lipsync_v1");
                request(Method::POST, "lipsync")?.multipart(form)
            }
            Op::LipsyncStatus { lipsync_id } => {
                request(Method::GET, &format!("lipsync/{}", id(&lipsync_id)?))?
            }
        };
        Ok(success(req.send().await?)?.json().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::{ElevenLabsOperation as Op, *};
    use crate::ElevenLabsConfig;
    use axum::{
        Json, Router,
        body::Bytes,
        http::{HeaderMap, Uri},
        routing::any,
    };
    async fn serve(method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Json<Value> {
        assert_eq!(h["xi-api-key"], "fixture");
        let data = String::from_utf8_lossy(&body);
        match uri.path() {
            "/v1/convai/agents/agent_1" => {
                assert_eq!(method, Method::PATCH);
                let patch = json!({"platform_settings":{"guardrails":{
                    "version":"1","synthetic_voice":{"is_enabled":true}
                }}});
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), patch);
            }
            "/v1/text-to-voice/design" => {
                let req = serde_json::from_slice::<Value>(&body).unwrap();
                assert_eq!(req["model_id"], "eleven_ttv_v4");
                assert_eq!(req["auto_generate_text"], true);
                assert!(req.get("text").is_none());
            }
            "/v1/text-to-voice" => assert!(data.contains("generated_voice_id")),
            "/v1/dubbing/project" => assert!(data.contains("dubbing_v2.5")),
            "/v1/lipsync" => assert!(data.contains("eleven_lipsync_v1")),
            "/v1/lipsync/job" | "/v1/dubbing/project/p/language/fr" => {
                assert_eq!(method, Method::GET);
            }
            _ => panic!("unexpected operation"),
        }
        Json(json!({"status":"ok"}))
    }

    #[tokio::test]
    async fn media_jobs_and_partial_guardrail_patch() {
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut provider = ElevenLabsTtsProvider::new(ElevenLabsConfig::new("fixture")).unwrap();
        provider.point_at(peer.local_addr().unwrap()).unwrap();
        let app = Router::new().fallback(any(serve));
        let server = tokio::spawn(async move { axum::serve(peer, app).await.unwrap() });
        let url = "https://example.test/asset";
        for op in [
            Op::VoiceChecks {
                agent_id: "agent_1".into(),
                synthetic_voice: Some(true),
                human_voice: None,
            },
            Op::Design {
                description: "A warm voice in a low register".into(),
                text: None,
            },
            Op::SaveVoice {
                generated_voice_id: "preview".into(),
                name: "Narrator".into(),
                description: "A warm voice in a low register".into(),
            },
            Op::Dub {
                source_url: url.into(),
                target_language: "fr".into(),
            },
            Op::Lipsync {
                video_url: url.into(),
                audio_url: url.into(),
            },
            Op::LipsyncStatus {
                lipsync_id: "job".into(),
            },
            Op::DubbingStatus {
                project_id: "p".into(),
                language_id: Some("fr".into()),
            },
        ] {
            assert_eq!(provider.execute(op).await.unwrap()["status"], "ok");
        }
        assert!(id("../another").is_err() && checks(None, None).is_err());
        assert!(source("http://example.test/".into()).is_err());
        server.abort();
    }
}
