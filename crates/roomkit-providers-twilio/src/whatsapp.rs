//! `WhatsApp` uses the Messages API with a scheme on both phone numbers.

use roomkit::ChannelError;
use roomkit::providers::sms::{SendOptions, SmsProvider};
use roomkit::providers::whatsapp::WhatsAppProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ProviderResult, RoomEvent};

use crate::{TwilioConfig, TwilioSms, TwilioVerifyOptions};

/// Send through a `WhatsApp`-enabled Twilio number or messaging service.
/// The channel keeps E.164 addresses. Only the wire format needs the scheme.
#[derive(Clone, Debug)]
pub struct TwilioWhatsApp(TwilioSms);

impl TwilioWhatsApp {
    /// Build a `WhatsApp` sender with the same credentials and webhook URL as SMS.
    ///
    /// # Errors
    ///
    /// Returns the same configuration errors as [`TwilioSms::new`].
    pub fn new(config: TwilioConfig) -> Result<Self, ProviderError> {
        TwilioSms::new(config).map(|sms| Self(sms.with_whatsapp_addresses()))
    }

    /// Check the webhook against its exact public URL.
    ///
    /// # Errors
    ///
    /// See [`TwilioSms::verify_signature`].
    pub fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: TwilioVerifyOptions,
    ) -> Result<bool, ChannelError> {
        self.0.verify_signature(payload, signature, options)
    }
}

impl WhatsAppProvider for TwilioWhatsApp {
    fn name(&self) -> &'static str {
        "twilio_whatsapp"
    }

    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        self.0.send(event, to, SendOptions::default()).await
    }
}
