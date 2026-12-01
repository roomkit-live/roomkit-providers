//! The Bot Framework's Teams part: its configuration, how its provider is
//! built, the calls the package sequences around its store, its readers of
//! an activity, and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_teams::{
    BotFrameworkTeamsOptions, CreateConversationOptions, ListMembersOptions, TeamsConfig,
    is_bot_added, parse_teams_activity, parse_teams_reactions, parse_teams_webhook,
};
use serde_json::Value;

use crate::sms_vendor::Keys;
use crate::teams_vendor::{Called, Kept, TeamsVendor};

/// The Bot Framework's Teams provider.
#[derive(Debug)]
pub(crate) struct BotFrameworkTeams;

type Provider = roomkit_providers_teams::BotFrameworkTeams;

impl TeamsVendor for BotFrameworkTeams {
    type Config = TeamsConfig;
    type Provider = Provider;

    const NAME: &'static str = "botframework";
    const RECORDED_AS: &'static str = "BotFrameworkTeamsProvider";
    const LABEL: &'static str = "teams";

    fn keyed(mut config: TeamsConfig, keys: &Keys) -> TeamsConfig {
        config.app_password = keys.get("app_password").cloned().flatten();
        config.certificate_private_key = keys.get("certificate_private_key").cloned().flatten();
        config
    }

    fn built(config: TeamsConfig) -> Result<Provider, ProviderError> {
        Provider::new(config, BotFrameworkTeamsOptions::default())
    }

    fn replaying(
        provider: Provider,
        fake: SocketAddr,
        clock: f64,
    ) -> Result<(Provider, ReplayWaits), ProviderError> {
        provider.replaying(fake, clock)
    }

    fn verified(provider: &Provider, payload: &[u8], signature: &str) -> bool {
        provider.verify_signature(payload, signature)
    }

    fn reference_of(activity: &Metadata) -> Result<Option<Kept>, ChannelError> {
        Provider::conversation_reference_of(activity)
    }

    fn sent_to<'a>(
        provider: &'a Provider,
        reference: &'a Metadata,
        event: &'a RoomEvent,
    ) -> Called<'a, ProviderResult> {
        Box::pin(provider.send_to_reference(reference, event))
    }

    fn personal_created<'a>(
        provider: &'a Provider,
        service_url: &'a str,
        user_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<Kept, ChannelError>> {
        let options = CreateConversationOptions { tenant_id };
        Box::pin(provider.personal_conversation_created(service_url, user_id, options))
    }

    fn channel_created<'a>(
        provider: &'a Provider,
        service_url: &'a str,
        channel_id: &'a str,
        tenant_id: Option<String>,
    ) -> Called<'a, Result<Kept, ChannelError>> {
        let options = CreateConversationOptions { tenant_id };
        Box::pin(provider.channel_conversation_created(service_url, channel_id, options))
    }

    fn member<'a>(
        provider: &'a Provider,
        activity: &'a Metadata,
        member_id: &'a str,
    ) -> Called<'a, Result<Option<Value>, ChannelError>> {
        Box::pin(async move {
            let member = provider.get_member(activity, member_id).await?;
            Ok(member.map(serde_json::to_value).transpose()?)
        })
    }

    fn members<'a>(
        provider: &'a Provider,
        activity: &'a Metadata,
        max_count: Option<usize>,
    ) -> Called<'a, Result<Value, ChannelError>> {
        Box::pin(async move {
            let options = ListMembersOptions { max_count };
            let members = provider.list_members(activity, options).await?;
            Ok(serde_json::to_value(members)?)
        })
    }

    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError> {
        parse_teams_webhook(payload, channel_id).map_err(ChannelError::from)
    }

    fn activity(payload: &Metadata) -> Result<Metadata, ChannelError> {
        parse_teams_activity(payload).map_err(ChannelError::from)
    }

    fn bot_added(payload: &Metadata, bot_id: Option<&str>) -> Result<bool, ChannelError> {
        is_bot_added(payload, bot_id).map_err(ChannelError::from)
    }

    fn reactions(payload: &Metadata) -> Result<Vec<Metadata>, ChannelError> {
        parse_teams_reactions(payload).map_err(ChannelError::from)
    }
}
