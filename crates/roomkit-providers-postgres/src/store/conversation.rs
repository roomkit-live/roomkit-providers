//! RoomKit conversation operations on [`PostgresStore`].
//! Keep these in the same order as the other SQL backend for comparison.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use roomkit::RoomFilter;
use roomkit::model::{
    ChannelBinding, ChannelId, ChannelType, EventId, Identity, IdentityId, Metadata, Observation,
    Participant, ParticipantId, Room, RoomEvent, RoomId, RoomStatus, Task, TaskId, ThreadSummary,
    Timestamp, Verification, VerificationRequest,
};
use roomkit::store::written;
use roomkit::store::{
    AdvanceDeliveredIndexOptions, CommitEventOptions, DeleteEventOptions, FindLatestRoomOptions,
    FindRoomIdByBindingOptions, FindRoomIdByChannelOptions, FindRoomIdByParticipantOptions,
    FindRoomIdsByChannelOptions, FindRoomsOptions, GetEventCountOptions, GetVerificationOptions,
    LinkAddressOptions, ListEventsOptions, ListRoomsOptions, ListTasksOptions,
    PatchRoomMetadataOptions, ResolveIdentityOptions, UnlinkAddressOptions,
};
use roomkit::telemetry::TelemetryProvider;
use roomkit::{ConversationStore, StoreError, VoiceDeliveryRecord};

use super::{PostgresStore, after_the_span, decoded_after_the_span};
use crate::error::Failure;
use crate::lent::cancellable;
use crate::withheld::values_withheld;
use crate::{
    events, identities, lookups, markers, members, rooms, side_effects, timeline, verifications,
    voice_deliveries,
};

/// What [`ConversationStore::load_room_context`] reads: Python's `(room,
/// bindings, participants)`.
type RoomRead = (Option<Room>, Vec<ChannelBinding>, Vec<Participant>);

impl ConversationStore for PostgresStore {
    fn connection<'a, W, T, E>(&'a self, work: W) -> impl Future<Output = Result<T, E>> + Send + 'a
    where
        W: Future<Output = Result<T, E>> + Send + 'a,
        T: Send + 'a,
        E: From<StoreError> + Send + 'a,
    {
        self.with_connection(work)
    }

    /// Python's `is_process_local = False`: the database outlives the
    /// process, and other processes share it.
    fn is_process_local(&self) -> bool {
        false
    }

    /// Python's `store._telemetry`, which the kit sets: what `store.<operation>`
    /// spans go to.
    fn set_telemetry(&self, provider: Arc<dyn TelemetryProvider>, record_sensitive_data: bool) {
        self.shared.telemetry.set(provider, record_sensitive_data);
    }

    async fn create_room(&self, room: Room) -> Result<Room, StoreError> {
        written::record(&room)?;
        self.spanned("create_room", "rooms", async {
            let client = self.client().await?;
            after_the_span(
                rooms::create(&*client, &room)
                    .await
                    .map_err(values_withheld("a room")),
            )
        })
        .await??;
        Ok(room)
    }

    async fn get_voice_delivery(
        &self,
        room_id: &RoomId,
        key_hash: &str,
    ) -> Result<Option<VoiceDeliveryRecord>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(voice_deliveries::get(&*client, room_id, key_hash)
                .await
                .map_err(values_withheld("a voice delivery"))?)
        })
        .await
    }

    async fn claim_voice_delivery(
        &self,
        record: VoiceDeliveryRecord,
    ) -> Result<VoiceDeliveryRecord, StoreError> {
        written::record(&record)?;
        if record.outcome.is_some() {
            return Err(StoreError::Value("A new claim must have no outcome".into()));
        }
        cancellable(async {
            let mut client = self.client().await?;
            Ok(voice_deliveries::claim(&mut client, record)
                .await
                .map_err(values_withheld("a voice delivery"))?)
        })
        .await
    }

    async fn complete_voice_delivery(
        &self,
        record: VoiceDeliveryRecord,
    ) -> Result<bool, StoreError> {
        let Some(outcome) = &record.outcome else {
            return Err(StoreError::Value("Completion requires an outcome".into()));
        };
        // Only the outcome is written. Other members belong to the original claim.
        let fields = Metadata::from_iter([("outcome".into(), serde_json::json!(outcome))]);
        written::delivery_results(&fields).map_err(|_| {
            StoreError::Value(
                "a voice delivery's outcome holds the character U+0000, which a store cannot keep"
                    .into(),
            )
        })?;
        cancellable(async {
            let mut client = self.client().await?;
            Ok(voice_deliveries::complete(&mut client, &record)
                .await
                .map_err(values_withheld("a voice delivery"))?)
        })
        .await
    }

    async fn get_room(&self, room_id: &RoomId) -> Result<Option<Room>, StoreError> {
        self.spanned("get_room", "rooms", async {
            let client = self.client().await?;
            decoded_after_the_span(
                rooms::get(&*client, room_id)
                    .await
                    .map_err(values_withheld("a room")),
            )
        })
        .await?
    }

    async fn update_room_if(
        &self,
        room: Room,
        status: RoomStatus,
        paused_at: Option<Timestamp>,
        last_activity_at: Option<Timestamp>,
    ) -> Result<Option<Room>, StoreError> {
        written::record(&room)?;
        self.spanned("update_room_if", "rooms", async {
            let mut client = self.client().await?;
            Ok(
                rooms::update_if(&mut client, room, status, paused_at, last_activity_at)
                    .await
                    .map_err(values_withheld("a room"))?,
            )
        })
        .await
    }

    async fn room_exists(&self, room_id: &RoomId) -> Result<bool, StoreError> {
        self.spanned("room_exists", "rooms", async {
            let client = self.client().await?;
            Ok(rooms::exists(&*client, room_id)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn update_room(&self, room: Room) -> Result<Room, StoreError> {
        written::record(&room)?;
        self.spanned("update_room", "rooms", async {
            let client = self.client().await?;
            Ok(rooms::write(&*client, room)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    /// One statement, as Python's store patches it: no commit falls between
    /// the read and the write.
    async fn patch_room_metadata(
        &self,
        room_id: &RoomId,
        patch: Metadata,
        options: PatchRoomMetadataOptions,
    ) -> Result<Option<Room>, StoreError> {
        written::room_metadata(&patch)?;
        self.spanned("patch_room_metadata", "rooms", async {
            let client = self.client().await?;
            Ok(
                rooms::patch_metadata(&*client, room_id, patch, &options.unset, written::now())
                    .await
                    .map_err(values_withheld("a room"))?,
            )
        })
        .await
    }

    async fn delete_room(&self, room_id: &RoomId) -> Result<bool, StoreError> {
        self.spanned("delete_room", "rooms", async {
            let client = self.client().await?;
            Ok(rooms::delete(&*client, room_id)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn list_rooms(&self, options: ListRoomsOptions) -> Result<Vec<Room>, StoreError> {
        self.spanned("list_rooms", "rooms", async {
            let client = self.client().await?;
            decoded_after_the_span(lookups::list(&*client, options.offset, options.limit).await)
        })
        .await?
    }

    async fn find_rooms(&self, options: FindRoomsOptions) -> Result<Vec<Room>, StoreError> {
        self.spanned("find_rooms", "rooms", async {
            let client = self.client().await?;
            decoded_after_the_span(
                lookups::find(&*client, options)
                    .await
                    .map_err(values_withheld("a room")),
            )
        })
        .await?
    }

    async fn find_latest_room(
        &self,
        participant_id: &ParticipantId,
        options: FindLatestRoomOptions,
    ) -> Result<Option<Room>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(lookups::find_latest(&*client, participant_id, &options)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn find_room_id_by_channel(
        &self,
        channel_id: &ChannelId,
        options: FindRoomIdByChannelOptions,
    ) -> Result<Option<RoomId>, StoreError> {
        let ids = FindRoomIdsByChannelOptions {
            room_filter: Some(RoomFilter {
                statuses: options.status.map(|status| vec![status]),
                organization_id: None,
            }),
            limit: 1,
            group: None,
        };
        let found = self.find_room_ids_by_channel(channel_id, ids).await?;
        Ok(found.into_iter().next())
    }

    async fn find_room_ids_by_channel(
        &self,
        channel_id: &ChannelId,
        options: FindRoomIdsByChannelOptions,
    ) -> Result<Vec<RoomId>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(lookups::find_ids_by_channel(&*client, channel_id, &options)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn find_room_id_by_binding(
        &self,
        channel_id: &ChannelId,
        participant_id: &str,
        options: FindRoomIdByBindingOptions,
    ) -> Result<Option<RoomId>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(
                lookups::find_by_binding(&*client, channel_id, participant_id, &options)
                    .await
                    .map_err(values_withheld("a room"))?,
            )
        })
        .await
    }

    async fn find_room_id_by_participant(
        &self,
        channel_id: &ChannelId,
        participant_id: &str,
        options: FindRoomIdByParticipantOptions,
    ) -> Result<Option<RoomId>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(
                lookups::find_by_participant(&*client, channel_id, participant_id, &options)
                    .await
                    .map_err(values_withheld("a room"))?,
            )
        })
        .await
    }

    async fn get_delivered_index(&self, room_id: &RoomId) -> Result<i64, StoreError> {
        self.spanned("get_delivered_index", "rooms", async {
            let client = self.client().await?;
            Ok(rooms::delivered_index(&*client, room_id)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn advance_delivered_index(
        &self,
        room_id: &RoomId,
        index: u64,
        options: AdvanceDeliveredIndexOptions,
    ) -> Result<bool, StoreError> {
        self.spanned("advance_delivered_index", "rooms", async {
            let client = self.client().await?;
            Ok(rooms::advance(&*client, room_id, index, options.force)
                .await
                .map_err(values_withheld("a room"))?)
        })
        .await
    }

    async fn get_private_state(
        &self,
        room_id: &RoomId,
        key: &str,
    ) -> Result<Option<Metadata>, StoreError> {
        self.spanned("get_private_state", "private_state", async {
            let client = self.client().await?;
            Ok(rooms::private_state(&*client, room_id, key)
                .await
                .map_err(values_withheld("a room's private state"))?)
        })
        .await
    }

    async fn set_private_state(
        &self,
        room_id: &RoomId,
        key: &str,
        value: Option<Metadata>,
    ) -> Result<(), StoreError> {
        written::private_state(room_id, key, value.as_ref())?;
        self.spanned("set_private_state", "private_state", async {
            let client = self.client().await?;
            Ok(
                rooms::set_private_state(&*client, room_id, key, value.as_ref())
                    .await
                    .map_err(values_withheld("a room's private state"))?,
            )
        })
        .await
    }

    async fn add_binding(&self, binding: ChannelBinding) -> Result<ChannelBinding, StoreError> {
        written::binding(&binding)?;
        self.spanned("add_binding", "bindings", async {
            let client = self.client().await?;
            members::add_binding(&*client, &binding)
                .await
                .map_err(values_withheld("a binding"))?;
            Ok(binding)
        })
        .await
    }

    async fn get_binding(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
    ) -> Result<Option<ChannelBinding>, StoreError> {
        self.spanned("get_binding", "bindings", async {
            let client = self.client().await?;
            decoded_after_the_span(
                members::binding(&*client, room_id, channel_id)
                    .await
                    .map_err(values_withheld("a binding")),
            )
        })
        .await?
    }

    async fn binding_exists(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
    ) -> Result<bool, StoreError> {
        self.spanned("binding_exists", "bindings", async {
            let client = self.client().await?;
            Ok(members::binding_exists(&*client, room_id, channel_id)
                .await
                .map_err(values_withheld("a binding"))?)
        })
        .await
    }

    async fn update_binding(&self, binding: ChannelBinding) -> Result<ChannelBinding, StoreError> {
        written::binding(&binding)?;
        self.spanned("update_binding", "bindings", async {
            let client = self.client().await?;
            members::update_binding(&*client, &binding)
                .await
                .map_err(values_withheld("a binding"))?;
            Ok(binding)
        })
        .await
    }

    async fn remove_binding(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
    ) -> Result<bool, StoreError> {
        self.spanned("remove_binding", "bindings", async {
            let client = self.client().await?;
            Ok(members::remove_binding(&*client, room_id, channel_id)
                .await
                .map_err(values_withheld("a binding"))?)
        })
        .await
    }

    async fn list_bindings(&self, room_id: &RoomId) -> Result<Vec<ChannelBinding>, StoreError> {
        self.spanned("list_bindings", "bindings", async {
            let client = self.client().await?;
            decoded_after_the_span(
                members::bindings(&*client, room_id)
                    .await
                    .map_err(values_withheld("a binding")),
            )
        })
        .await?
    }

    /// The three reads over one connection, one checkout instead of three.
    async fn load_room_context(&self, room_id: &RoomId) -> Result<RoomRead, StoreError> {
        self.spanned("load_room_context", "rooms", async {
            let client = self.client().await?;
            let read: Result<RoomRead, Failure> = async {
                let Some(room) = rooms::get(&*client, room_id).await? else {
                    return Ok((None, Vec::new(), Vec::new()));
                };
                Ok((
                    Some(room),
                    members::bindings(&*client, room_id).await?,
                    members::participants(&*client, room_id).await?,
                ))
            }
            .await;
            decoded_after_the_span(read.map_err(values_withheld("a room")))
        })
        .await?
    }

    async fn add_participant(&self, participant: Participant) -> Result<Participant, StoreError> {
        written::record(&participant)?;
        self.spanned("add_participant", "participants", async {
            let client = self.client().await?;
            members::add_participant(&*client, &participant)
                .await
                .map_err(values_withheld("a participant"))?;
            Ok(participant)
        })
        .await
    }

    async fn get_participant(
        &self,
        room_id: &RoomId,
        participant_id: &ParticipantId,
    ) -> Result<Option<Participant>, StoreError> {
        self.spanned("get_participant", "participants", async {
            let client = self.client().await?;
            decoded_after_the_span(
                members::participant(&*client, room_id, participant_id)
                    .await
                    .map_err(values_withheld("a participant")),
            )
        })
        .await?
    }

    async fn update_participant(
        &self,
        participant: Participant,
    ) -> Result<Participant, StoreError> {
        written::record(&participant)?;
        self.spanned("update_participant", "participants", async {
            let client = self.client().await?;
            after_the_span(
                members::update_participant(&*client, &participant)
                    .await
                    .map_err(values_withheld("a participant")),
            )
        })
        .await??;
        Ok(participant)
    }

    async fn delete_participant(
        &self,
        room_id: &RoomId,
        participant_id: &ParticipantId,
    ) -> Result<(), StoreError> {
        self.spanned("delete_participant", "participants", async {
            let client = self.client().await?;
            Ok(
                members::delete_participant(&*client, room_id, participant_id)
                    .await
                    .map_err(values_withheld("a participant"))?,
            )
        })
        .await
    }

    async fn list_participants(&self, room_id: &RoomId) -> Result<Vec<Participant>, StoreError> {
        self.spanned("list_participants", "participants", async {
            let client = self.client().await?;
            decoded_after_the_span(
                members::participants(&*client, room_id)
                    .await
                    .map_err(values_withheld("a participant")),
            )
        })
        .await?
    }

    async fn create_identity(&self, identity: Identity) -> Result<Identity, StoreError> {
        written::record(&identity)?;
        cancellable(async {
            let mut client = self.client().await?;
            identities::create(&mut client, &identity)
                .await
                .map_err(values_withheld("an identity"))?;
            Ok(identity)
        })
        .await
    }

    async fn get_identity(&self, identity_id: &IdentityId) -> Result<Option<Identity>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(identities::get(&*client, identity_id)
                .await
                .map_err(values_withheld("an identity"))?)
        })
        .await
    }

    async fn resolve_identity(
        &self,
        channel_type: &ChannelType,
        address: &str,
        options: ResolveIdentityOptions,
    ) -> Result<Option<Identity>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(identities::resolve(
                &*client,
                channel_type,
                address,
                options.organization_id.as_deref(),
            )
            .await
            .map_err(values_withheld("an identity"))?)
        })
        .await
    }

    async fn link_address(
        &self,
        identity_id: &IdentityId,
        channel_type: &ChannelType,
        address: &str,
        options: LinkAddressOptions,
    ) -> Result<(), StoreError> {
        let channel_type_text = channel_type.to_string();
        written::texts(
            "an identity",
            &[
                ("identity_id", identity_id.as_str()),
                ("channel_type", channel_type_text.as_str()),
                ("address", address),
                (
                    "organization_id",
                    options.organization_id.as_deref().unwrap_or_default(),
                ),
            ],
        )?;
        cancellable(async {
            let mut client = self.client().await?;
            Ok(identities::link(
                &mut client,
                identity_id,
                channel_type,
                address,
                options.organization_id.as_deref(),
            )
            .await
            .map_err(values_withheld("an identity"))?)
        })
        .await
    }

    async fn unlink_address(
        &self,
        identity_id: &IdentityId,
        channel_type: &ChannelType,
        address: &str,
        options: UnlinkAddressOptions,
    ) -> Result<(), StoreError> {
        cancellable(async {
            let mut client = self.client().await?;
            Ok(identities::unlink(
                &mut client,
                identity_id,
                channel_type,
                address,
                options.organization_id.as_deref(),
            )
            .await
            .map_err(values_withheld("an identity"))?)
        })
        .await
    }

    async fn get_verification(
        &self,
        identity_id: &IdentityId,
        options: GetVerificationOptions,
    ) -> Result<Option<Verification>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(
                verifications::get(&*client, identity_id, options.organization_id.as_deref())
                    .await
                    .map_err(values_withheld("a verification"))?,
            )
        })
        .await
    }

    async fn put_verification(
        &self,
        verification: Verification,
    ) -> Result<Verification, StoreError> {
        written::record(&verification)?;
        cancellable(async {
            let client = self.client().await?;
            verifications::put(&*client, &verification)
                .await
                .map_err(values_withheld("a verification"))?;
            Ok(verification)
        })
        .await
    }

    async fn list_verifications_in_force(&self) -> Result<Vec<Verification>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(verifications::in_force(&*client).await?)
        })
        .await
    }

    async fn create_verification_request(
        &self,
        request: VerificationRequest,
    ) -> Result<VerificationRequest, StoreError> {
        written::record(&request)?;
        cancellable(async {
            let client = self.client().await?;
            verifications::create_request(&*client, &request)
                .await
                .map_err(values_withheld("a verification request"))?;
            Ok(request)
        })
        .await
    }

    async fn get_verification_request(
        &self,
        request_id: &str,
    ) -> Result<Option<VerificationRequest>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(verifications::request(&*client, request_id)
                .await
                .map_err(values_withheld("a verification request"))?)
        })
        .await
    }

    async fn update_verification_request(
        &self,
        request: VerificationRequest,
    ) -> Result<VerificationRequest, StoreError> {
        written::record(&request)?;
        cancellable(async {
            let client = self.client().await?;
            verifications::update_request(&*client, &request)
                .await
                .map_err(values_withheld("a verification request"))?;
            Ok(request)
        })
        .await
    }

    async fn check_idempotency(
        &self,
        room_id: &RoomId,
        key: &str,
        channel_id: Option<&ChannelId>,
    ) -> Result<bool, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(events::key_held(&*client, room_id, channel_id, key)
                .await
                .map_err(values_withheld("an event"))?)
        })
        .await
    }

    async fn get_event_by_idempotency_key(
        &self,
        room_id: &RoomId,
        key: &str,
        channel_id: Option<&ChannelId>,
    ) -> Result<Option<RoomEvent>, StoreError> {
        self.spanned("get_event_by_idempotency_key", "events", async {
            let client = self.client().await?;
            decoded_after_the_span(
                events::by_key(&*client, room_id, channel_id, key)
                    .await
                    .map_err(values_withheld("an event")),
            )
        })
        .await?
    }

    async fn commit_event(
        &self,
        room_id: &RoomId,
        mut event: RoomEvent,
        options: CommitEventOptions,
    ) -> Result<RoomEvent, StoreError> {
        let CommitEventOptions {
            mut target,
            activity,
        } = options;
        written::event(&mut event)?;
        if let Some(target) = &mut target {
            written::event(target)?;
        }
        self.spanned("commit_event", "events", async {
            let at = activity.then(written::now);
            let mut client = self.client().await?;
            // Boxed: a commit's statements make a future past what callers hold on
            // their stacks.
            Ok(
                Box::pin(events::commit(&mut client, room_id, event, target, at))
                    .await
                    .map_err(values_withheld("an event"))?,
            )
        })
        .await
    }

    async fn add_event(&self, mut event: RoomEvent) -> Result<RoomEvent, StoreError> {
        written::event(&mut event)?;
        self.spanned("add_event", "events", async {
            let mut client = self.client().await?;
            Ok(Box::pin(events::add(&mut client, event))
                .await
                .map_err(values_withheld("an event"))?)
        })
        .await
    }

    async fn add_event_auto_index(
        &self,
        room_id: &RoomId,
        mut event: RoomEvent,
    ) -> Result<RoomEvent, StoreError> {
        written::event(&mut event)?;
        self.spanned("add_event_auto_index", "events", async {
            let mut client = self.client().await?;
            Ok(
                Box::pin(events::add_auto_indexed(&mut client, room_id, event))
                    .await
                    .map_err(values_withheld("an event"))?,
            )
        })
        .await
    }

    /// Python's `records_delivery_results_alone = True`: the record writes
    /// the event's `delivery_results` alone, in one statement no change of
    /// the event can come between (RFC §5.13).
    fn records_delivery_results_alone(&self) -> bool {
        true
    }

    async fn record_delivery_results(
        &self,
        room_id: &RoomId,
        event_id: &EventId,
        results: Metadata,
    ) -> Result<(), StoreError> {
        written::delivery_results(&results)?;
        self.spanned("record_delivery_results", "events", async {
            let client = self.client().await?;
            Ok(events::record_results(&*client, room_id, event_id, results).await?)
        })
        .await
    }

    async fn write_change_target(
        &self,
        room_id: &RoomId,
        mut target: RoomEvent,
    ) -> Result<(), StoreError> {
        written::event(&mut target)?;
        self.spanned("write_change_target", "events", async {
            let mut client = self.client().await?;
            Ok(Box::pin(events::write_target(&mut client, room_id, target))
                .await
                .map_err(values_withheld("an event"))?)
        })
        .await
    }

    async fn get_event(&self, event_id: &EventId) -> Result<Option<RoomEvent>, StoreError> {
        self.spanned("get_event", "events", async {
            let client = self.client().await?;
            decoded_after_the_span(
                events::get(&*client, event_id)
                    .await
                    .map_err(values_withheld("an event")),
            )
        })
        .await?
    }

    async fn update_event(&self, mut event: RoomEvent) -> Result<RoomEvent, StoreError> {
        written::event(&mut event)?;
        self.spanned("update_event", "events", async {
            let mut client = self.client().await?;
            Ok(Box::pin(events::update(&mut client, event))
                .await
                .map_err(values_withheld("an event"))?)
        })
        .await
    }

    async fn delete_event(
        &self,
        room_id: &RoomId,
        event_id: &EventId,
        options: DeleteEventOptions,
    ) -> Result<Vec<RoomEvent>, StoreError> {
        self.spanned("delete_event", "events", async {
            let mut client = self.client().await?;
            Ok(
                events::delete(&mut client, room_id, event_id, options.cascade_replies)
                    .await
                    .map_err(values_withheld("an event"))?,
            )
        })
        .await
    }

    async fn get_event_count(
        &self,
        room_id: &RoomId,
        options: GetEventCountOptions,
    ) -> Result<u64, StoreError> {
        let filter = options.event_filter;
        if let Some(filter) = &filter {
            filter.validate()?;
        }
        self.spanned("get_event_count", "events", async {
            let client = self.client().await?;
            Ok(timeline::count(&*client, room_id, filter.as_ref())
                .await
                .map_err(values_withheld("an event"))?)
        })
        .await
    }

    async fn list_events(
        &self,
        room_id: &RoomId,
        options: ListEventsOptions,
    ) -> Result<Vec<RoomEvent>, StoreError> {
        options.validate()?;
        self.spanned("list_events", "events", async {
            let client = self.client().await?;
            decoded_after_the_span(
                timeline::page(&*client, room_id, &options)
                    .await
                    .map_err(values_withheld("an event")),
            )
        })
        .await?
    }

    async fn get_thread_summaries(
        &self,
        room_id: &RoomId,
        root_event_ids: &[EventId],
    ) -> Result<BTreeMap<EventId, ThreadSummary>, StoreError> {
        if root_event_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.spanned("get_thread_summaries", "events", async {
            let client = self.client().await?;
            Ok(
                timeline::thread_summaries(&*client, room_id, root_event_ids)
                    .await
                    .map_err(values_withheld("an event"))?,
            )
        })
        .await
    }

    async fn mark_read(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
        event_id: &EventId,
    ) -> Result<(), StoreError> {
        written::texts(
            "a read marker",
            &[
                ("room_id", room_id.as_str()),
                ("channel_id", channel_id.as_str()),
                ("event_id", event_id.as_str()),
            ],
        )?;
        cancellable(async {
            let client = self.client().await?;
            Ok(markers::mark(&*client, room_id, channel_id, event_id)
                .await
                .map_err(values_withheld("a read marker"))?)
        })
        .await
    }

    async fn mark_all_read(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
    ) -> Result<(), StoreError> {
        written::texts(
            "a read marker",
            &[
                ("room_id", room_id.as_str()),
                ("channel_id", channel_id.as_str()),
            ],
        )?;
        cancellable(async {
            let client = self.client().await?;
            Ok(markers::mark_all(&*client, room_id, channel_id)
                .await
                .map_err(values_withheld("a read marker"))?)
        })
        .await
    }

    async fn get_unread_count(
        &self,
        room_id: &RoomId,
        channel_id: &ChannelId,
    ) -> Result<u64, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(markers::unread(&*client, room_id, channel_id)
                .await
                .map_err(values_withheld("a read marker"))?)
        })
        .await
    }

    async fn list_read_markers(
        &self,
        room_id: &RoomId,
    ) -> Result<BTreeMap<ChannelId, u64>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(markers::list(&*client, room_id)
                .await
                .map_err(values_withheld("a read marker"))?)
        })
        .await
    }

    async fn add_task(&self, task: Task) -> Result<Task, StoreError> {
        written::record(&task)?;
        cancellable(async {
            let client = self.client().await?;
            side_effects::add_task(&*client, &task)
                .await
                .map_err(values_withheld("a task"))?;
            Ok(task)
        })
        .await
    }

    async fn get_task(&self, task_id: &TaskId) -> Result<Option<Task>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(side_effects::task(&*client, task_id)
                .await
                .map_err(values_withheld("a task"))?)
        })
        .await
    }

    async fn update_task(&self, task: Task) -> Result<Task, StoreError> {
        written::record(&task)?;
        cancellable(async {
            let client = self.client().await?;
            side_effects::update_task(&*client, &task)
                .await
                .map_err(values_withheld("a task"))?;
            Ok(task)
        })
        .await
    }

    async fn add_observation(&self, observation: Observation) -> Result<Observation, StoreError> {
        written::record(&observation)?;
        cancellable(async {
            let client = self.client().await?;
            side_effects::add_observation(&*client, &observation)
                .await
                .map_err(values_withheld("an observation"))?;
            Ok(observation)
        })
        .await
    }

    async fn list_tasks(
        &self,
        room_id: &RoomId,
        options: ListTasksOptions,
    ) -> Result<Vec<Task>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(side_effects::tasks(&*client, room_id, options.status)
                .await
                .map_err(values_withheld("a task"))?)
        })
        .await
    }

    async fn list_observations(&self, room_id: &RoomId) -> Result<Vec<Observation>, StoreError> {
        cancellable(async {
            let client = self.client().await?;
            Ok(side_effects::observations(&*client, room_id)
                .await
                .map_err(values_withheld("an observation"))?)
        })
        .await
    }

    /// Closes the pool if the store opened it, the connections still in use
    /// given a second to come back: Python's `close()` as the kit's close
    /// runs it. A pool handed in stays its owner's. A second close does
    /// nothing; [`init`](Self::init) opens a new pool.
    async fn close(&self) {
        self.close_pool().await;
    }
}
