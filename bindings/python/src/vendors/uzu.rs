//! Uzu's on-device provider.

use std::net::SocketAddr;

use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_uzu::UzuConfig;

use crate::vendor::Vendor;

#[derive(Debug)]
pub(crate) struct Uzu;

impl Vendor for Uzu {
    type Config = UzuConfig;
    type Provider = roomkit_providers_uzu::Uzu;

    const NAME: &'static str = "uzu";
    const RECORDED_AS: &'static str = "uzu";
    const LABEL: &'static str = "uzu";

    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", feature = "uzu-vulkan")
    ))]
    fn library(
        provider: &std::sync::Arc<Self::Provider>,
    ) -> Option<std::sync::Arc<dyn crate::model_library::Library>> {
        Some(std::sync::Arc::<Self::Provider>::clone(provider))
    }

    fn keyed(config: UzuConfig, _: Option<String>) -> UzuConfig {
        config
    }
    fn label(provider: &Self::Provider) -> &str {
        provider.label()
    }
    fn built(config: UzuConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        _: Self::Provider,
        _: SocketAddr,
        _: f64,
    ) -> Result<(Self::Provider, ReplayWaits), ProviderError> {
        Err(ProviderError::new(
            "Uzu runs in process and has no HTTP replay endpoint",
            ProviderErrorOptions {
                provider: Self::LABEL.into(),
                ..Default::default()
            },
        ))
    }
}

#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", feature = "uzu-vulkan")
))]
mod library {
    use crate::{
        errors::Failure,
        model_library::{Library, Operation},
        provider::written,
    };
    use std::sync::Arc;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    impl Library for roomkit_providers_uzu::Uzu {
        fn prepare(self: Arc<Self>) -> Operation<String> {
            Box::pin(async move { written(&self.prepare_model().await?, "Mirai model") })
        }
        fn models(self: Arc<Self>) -> Operation<String> {
            Box::pin(async move { written(&self.managed_models().await?, "Mirai catalogue") })
        }
        fn remove(self: Arc<Self>, id: String, revision: String) -> Operation<()> {
            Box::pin(async move {
                self.remove_model(&id, &revision)
                    .await
                    .map_err(Failure::from)
            })
        }
        fn install(
            self: Arc<Self>,
            id: String,
            revision: String,
            cancel: CancellationToken,
            bytes: watch::Sender<(u64, u64)>,
        ) -> Operation<()> {
            Box::pin(async move {
                self.install_model(&id, &revision, &cancel, |done, total| {
                    bytes.send_replace((done, total));
                })
                .await
                .map_err(Failure::from)
            })
        }
    }
}
