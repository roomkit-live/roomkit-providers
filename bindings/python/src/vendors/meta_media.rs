//! Muse Video 2 jobs and Responses streams.
use crate::{
    errors::Failure,
    media::{Answer, MediaVendor},
    stream::Feed,
};
use roomkit_providers_client::items::{items, next};
use roomkit_providers_meta::{MediaInput, MetaMedia, MetaVideoJob};
use std::{sync::Arc, time::Duration};

pub(super) struct Meta(MetaMedia);

fn job(value: &MetaVideoJob) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::refused("invalid Muse Video job", "meta"))
}

impl MediaVendor for Meta {
    fn name() -> &'static str {
        "meta"
    }
    fn build(config: &str, key: String) -> Result<Arc<dyn MediaVendor>, String> {
        #[derive(serde::Deserialize)]
        struct Config {
            base_url: String,
            timeout_s: u32,
        }
        let c: Config =
            serde_json::from_str(config).map_err(|_| "invalid Meta media configuration")?;
        let media =
            MetaMedia::with_endpoint(key, &c.base_url, Duration::from_secs(c.timeout_s.into()))
                .map_err(|e| e.to_string())?;
        Ok(Arc::new(Self(media)))
    }
    fn create(self: Arc<Self>, request: String) -> Answer<String> {
        Box::pin(async move {
            let req = serde_json::from_str(&request)
                .map_err(|_| Failure::refused("invalid Muse Video request", "meta"))?;
            job(&self.0.create(&req).await?)
        })
    }
    fn get(self: Arc<Self>, id: String) -> Answer<String> {
        Box::pin(async move { job(&self.0.get(&id).await?) })
    }
    fn wait(self: Arc<Self>, id: String, interval: Duration, timeout: Duration) -> Answer<String> {
        Box::pin(async move { job(&self.0.wait(&id, interval, timeout).await?) })
    }
    fn download(self: Arc<Self>, id: String) -> Answer<Vec<u8>> {
        Box::pin(async move { Ok(self.0.download(&id).await?) })
    }
    fn stream(self: Arc<Self>, model: String, prompt: String, media: String) -> Feed {
        Box::pin(items(move |out| async move {
            let Ok(inputs) = serde_json::from_str::<Vec<MediaInput>>(&media) else {
                out.give(Err(Failure::refused("invalid Meta media inputs", "meta")))
                    .await;
                return;
            };
            let mut stream = self.0.stream(&model, &prompt, &inputs);
            while let Some(delta) = next(&mut stream).await {
                out.give(
                    delta
                        .map(|s| serde_json::Value::String(s).to_string())
                        .map_err(Failure::from),
                )
                .await;
            }
        }))
    }
}
