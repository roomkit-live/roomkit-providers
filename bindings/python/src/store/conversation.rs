//! The operations of any native conversation store, with arguments in Python signature order.

use super::{
    filters::{Events, Rooms},
    read, write,
};
use roomkit::model::{ChannelId, EventId};
use roomkit::store::{
    AdvanceDeliveredIndexOptions, CommitEventOptions, DeleteEventOptions, FindLatestRoomOptions,
    FindRoomIdByBindingOptions, FindRoomIdByChannelOptions, FindRoomIdByParticipantOptions,
    FindRoomIdsByChannelOptions, FindRoomsOptions, GetConversationOptions, GetEventCountOptions,
    GetTimelineOptions, GetVerificationOptions, LinkAddressOptions, ListEventsOptions,
    ListRoomsOptions, ListTasksOptions, PatchRoomMetadataOptions, ResolveIdentityOptions,
    UnlinkAddressOptions,
};
use roomkit::{ConversationStore, StoreError};

pub(super) async fn execute(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "get_voice_delivery" => {
            let (room_id, key_hash): (_, String) = read(args)?;
            write(&store.get_voice_delivery(&room_id, &key_hash).await?)
        }
        "claim_voice_delivery" => {
            let (record,) = read(args)?;
            write(&store.claim_voice_delivery(record).await?)
        }
        "complete_voice_delivery" => {
            let (record,) = read(args)?;
            write(&store.complete_voice_delivery(record).await?)
        }
        "close" => {
            store.close().await;
            write(&())
        }
        "create_room" => {
            let (room,) = read(args)?;
            write(&store.create_room(room).await?)
        }
        "get_room" => {
            let (room_id,) = read(args)?;
            write(&store.get_room(&room_id).await?)
        }
        "update_room" => {
            let (room,) = read(args)?;
            write(&store.update_room(room).await?)
        }
        "update_room_if" => {
            let (room, status, paused_at, last_activity_at) = read(args)?;
            write(
                &store
                    .update_room_if(room, status, paused_at, last_activity_at)
                    .await?,
            )
        }
        "room_exists" => {
            let (room_id,) = read(args)?;
            write(&store.room_exists(&room_id).await?)
        }
        "get_delivered_index" => {
            let (room_id,) = read(args)?;
            write(&store.get_delivered_index(&room_id).await?)
        }
        "advance_delivered_index" => {
            let (room_id, index, force) = read(args)?;
            let options = AdvanceDeliveredIndexOptions { force };
            write(
                &store
                    .advance_delivered_index(&room_id, index, options)
                    .await?,
            )
        }
        "get_private_state" => {
            let (room_id, key): (_, String) = read(args)?;
            write(&store.get_private_state(&room_id, &key).await?)
        }
        "set_private_state" => {
            let (room_id, key, value): (_, String, _) = read(args)?;
            write(&store.set_private_state(&room_id, &key, value).await?)
        }
        "patch_room_metadata" => {
            let (room_id, patch, unset) = read(args)?;
            let options = PatchRoomMetadataOptions { unset };
            write(&store.patch_room_metadata(&room_id, patch, options).await?)
        }
        "delete_room" => {
            let (room_id,) = read(args)?;
            write(&store.delete_room(&room_id).await?)
        }
        _ => lookup(store, method, args).await,
    }
}

async fn lookup(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "list_rooms" => {
            let (offset, limit) = read(args)?;
            let options = ListRoomsOptions { offset, limit };
            write(&store.list_rooms(options).await?)
        }
        "find_rooms" => {
            let (organization_id, status, metadata_filter, limit, offset) = read(args)?;
            let options = FindRoomsOptions {
                organization_id,
                status,
                metadata_filter,
                limit,
                offset,
            };
            write(&store.find_rooms(options).await?)
        }
        "find_latest_room" => {
            let (participant_id, channel_type, status) = read(args)?;
            let options = FindLatestRoomOptions {
                channel_type,
                status,
            };
            write(&store.find_latest_room(&participant_id, options).await?)
        }
        "find_room_id_by_channel" => {
            let (channel_id, status) = read(args)?;
            let options = FindRoomIdByChannelOptions { status };
            write(&store.find_room_id_by_channel(&channel_id, options).await?)
        }
        "find_room_id_by_binding" => {
            let (channel_id, participant_id, identity_id, room_filter, recipient_key): (
                _,
                String,
                _,
                Option<Rooms>,
                _,
            ) = read(args)?;
            let options = FindRoomIdByBindingOptions {
                identity_id,
                room_filter: room_filter.map(|filter| filter.0),
                recipient_key,
            };
            write(
                &store
                    .find_room_id_by_binding(&channel_id, &participant_id, options)
                    .await?,
            )
        }
        "find_room_id_by_participant" => {
            let (channel_id, participant_id, identity_id, room_filter): (
                _,
                String,
                _,
                Option<Rooms>,
            ) = read(args)?;
            let options = FindRoomIdByParticipantOptions {
                identity_id,
                room_filter: room_filter.map(|filter| filter.0),
            };
            write(
                &store
                    .find_room_id_by_participant(&channel_id, &participant_id, options)
                    .await?,
            )
        }
        "find_room_ids_by_channel" => {
            let (channel_id, room_filter, limit, group): (_, Option<Rooms>, _, _) = read(args)?;
            let options = FindRoomIdsByChannelOptions {
                room_filter: room_filter.map(|filter| filter.0),
                limit,
                group,
            };
            write(&store.find_room_ids_by_channel(&channel_id, options).await?)
        }
        _ => timeline(store, method, args).await,
    }
}

async fn timeline(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "add_event" => {
            let (event,) = read(args)?;
            write(&store.add_event(event).await?)
        }
        "get_event" => {
            let (event_id,) = read(args)?;
            write(&store.get_event(&event_id).await?)
        }
        "update_event" => {
            let (event,) = read(args)?;
            write(&store.update_event(event).await?)
        }
        "write_change_target" => {
            let (room_id, target) = read(args)?;
            write(&store.write_change_target(&room_id, target).await?)
        }
        "record_delivery_results" => {
            let (room_id, event_id, results) = read(args)?;
            write(
                &store
                    .record_delivery_results(&room_id, &event_id, results)
                    .await?,
            )
        }
        "delete_event" => {
            let (room_id, event_id, cascade_replies) = read(args)?;
            let options = DeleteEventOptions { cascade_replies };
            write(&store.delete_event(&room_id, &event_id, options).await?)
        }
        "list_events" => {
            let (
                room_id,
                offset,
                limit,
                visibility_filter,
                after_index,
                before_index,
                event_filter,
                newest_first,
            ): (_, _, _, _, _, _, Option<Events>, _) = read(args)?;
            let options = ListEventsOptions {
                offset,
                limit,
                visibility_filter,
                after_index,
                before_index,
                event_filter: event_filter.map(|filter| filter.0),
                newest_first,
            };
            write(&store.list_events(&room_id, options).await?)
        }
        _ => history(store, method, args).await,
    }
}

async fn history(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "get_thread_summaries" => {
            let (room_id, root_event_ids): (_, Vec<EventId>) = read(args)?;
            write(
                &store
                    .get_thread_summaries(&room_id, &root_event_ids)
                    .await?,
            )
        }
        "check_idempotency" => {
            let (room_id, key, channel_id): (_, String, Option<ChannelId>) = read(args)?;
            write(
                &store
                    .check_idempotency(&room_id, &key, channel_id.as_ref())
                    .await?,
            )
        }
        "get_event_by_idempotency_key" => {
            let (room_id, key, channel_id): (_, String, Option<ChannelId>) = read(args)?;
            write(
                &store
                    .get_event_by_idempotency_key(&room_id, &key, channel_id.as_ref())
                    .await?,
            )
        }
        "get_event_count" => {
            let (room_id, event_filter): (_, Option<Events>) = read(args)?;
            let options = GetEventCountOptions {
                event_filter: event_filter.map(|filter| filter.0),
            };
            write(&store.get_event_count(&room_id, options).await?)
        }
        "add_event_auto_index" => {
            let (room_id, event) = read(args)?;
            write(&store.add_event_auto_index(&room_id, event).await?)
        }
        "commit_event" => {
            let (room_id, event, target, activity) = read(args)?;
            let options = CommitEventOptions { target, activity };
            write(&store.commit_event(&room_id, event, options).await?)
        }
        "get_conversation" => {
            let (room_id, limit, after_index) = read(args)?;
            let options = GetConversationOptions { limit, after_index };
            write(&store.get_conversation(&room_id, options).await?)
        }
        "get_timeline" => {
            let (room_id, event_filter, limit, after_index, newest_first): (
                _,
                Option<Events>,
                _,
                _,
                _,
            ) = read(args)?;
            let options = GetTimelineOptions {
                event_filter: event_filter.map(|filter| filter.0),
                limit,
                after_index,
                newest_first,
            };
            write(&store.get_timeline(&room_id, options).await?)
        }
        _ => members(store, method, args).await,
    }
}

async fn members(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "add_binding" => {
            let (binding,) = read(args)?;
            write(&store.add_binding(binding).await?)
        }
        "update_binding" => {
            let (binding,) = read(args)?;
            write(&store.update_binding(binding).await?)
        }
        "get_binding" => {
            let (room_id, channel_id) = read(args)?;
            write(&store.get_binding(&room_id, &channel_id).await?)
        }
        "binding_exists" => {
            let (room_id, channel_id) = read(args)?;
            write(&store.binding_exists(&room_id, &channel_id).await?)
        }
        "remove_binding" => {
            let (room_id, channel_id) = read(args)?;
            write(&store.remove_binding(&room_id, &channel_id).await?)
        }
        "list_bindings" => {
            let (room_id,) = read(args)?;
            write(&store.list_bindings(&room_id).await?)
        }
        "add_participant" => {
            let (participant,) = read(args)?;
            write(&store.add_participant(participant).await?)
        }
        "update_participant" => {
            let (participant,) = read(args)?;
            write(&store.update_participant(participant).await?)
        }
        "get_participant" => {
            let (room_id, participant_id) = read(args)?;
            write(&store.get_participant(&room_id, &participant_id).await?)
        }
        "delete_participant" => {
            let (room_id, participant_id) = read(args)?;
            write(&store.delete_participant(&room_id, &participant_id).await?)
        }
        "list_participants" => {
            let (room_id,) = read(args)?;
            write(&store.list_participants(&room_id).await?)
        }
        "mark_read" => {
            let (room_id, channel_id, event_id) = read(args)?;
            write(&store.mark_read(&room_id, &channel_id, &event_id).await?)
        }
        "mark_all_read" => {
            let (room_id, channel_id) = read(args)?;
            write(&store.mark_all_read(&room_id, &channel_id).await?)
        }
        "get_unread_count" => {
            let (room_id, channel_id) = read(args)?;
            write(&store.get_unread_count(&room_id, &channel_id).await?)
        }
        "list_read_markers" => {
            let (room_id,) = read(args)?;
            write(&store.list_read_markers(&room_id).await?)
        }
        "load_room_context" => {
            let (room_id,) = read(args)?;
            write(&store.load_room_context(&room_id).await?)
        }
        _ => records(store, method, args).await,
    }
}

async fn records(
    store: &impl ConversationStore,
    method: &str,
    args: &str,
) -> Result<String, StoreError> {
    match method {
        "create_identity" => {
            let (identity,) = read(args)?;
            write(&store.create_identity(identity).await?)
        }
        "get_identity" => {
            let (identity_id,) = read(args)?;
            write(&store.get_identity(&identity_id).await?)
        }
        "resolve_identity" => {
            let (channel_type, address, organization_id): (_, String, _) = read(args)?;
            let options = ResolveIdentityOptions { organization_id };
            write(
                &store
                    .resolve_identity(&channel_type, &address, options)
                    .await?,
            )
        }
        "link_address" => {
            let (identity_id, channel_type, address, organization_id): (_, _, String, _) =
                read(args)?;
            let options = LinkAddressOptions { organization_id };
            write(
                &store
                    .link_address(&identity_id, &channel_type, &address, options)
                    .await?,
            )
        }
        "unlink_address" => {
            let (identity_id, channel_type, address, organization_id): (_, _, String, _) =
                read(args)?;
            let options = UnlinkAddressOptions { organization_id };
            write(
                &store
                    .unlink_address(&identity_id, &channel_type, &address, options)
                    .await?,
            )
        }
        "get_verification" => {
            let (identity_id, organization_id) = read(args)?;
            let options = GetVerificationOptions { organization_id };
            write(&store.get_verification(&identity_id, options).await?)
        }
        "put_verification" => {
            let (verification,) = read(args)?;
            write(&store.put_verification(verification).await?)
        }
        "list_verifications_in_force" => write(&store.list_verifications_in_force().await?),
        "create_verification_request" => {
            let (request,) = read(args)?;
            write(&store.create_verification_request(request).await?)
        }
        "update_verification_request" => {
            let (request,) = read(args)?;
            write(&store.update_verification_request(request).await?)
        }
        "get_verification_request" => {
            let (request_id,): (String,) = read(args)?;
            write(&store.get_verification_request(&request_id).await?)
        }
        "add_task" => {
            let (task,) = read(args)?;
            write(&store.add_task(task).await?)
        }
        "update_task" => {
            let (task,) = read(args)?;
            write(&store.update_task(task).await?)
        }
        "get_task" => {
            let (task_id,) = read(args)?;
            write(&store.get_task(&task_id).await?)
        }
        "list_tasks" => {
            let (room_id, status) = read(args)?;
            let options = ListTasksOptions { status };
            write(&store.list_tasks(&room_id, options).await?)
        }
        "add_observation" => {
            let (observation,) = read(args)?;
            write(&store.add_observation(observation).await?)
        }
        "list_observations" => {
            let (room_id,) = read(args)?;
            write(&store.list_observations(&room_id).await?)
        }
        _ => Err(StoreError::Value("Unknown store operation".into())),
    }
}
