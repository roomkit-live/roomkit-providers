use std::sync::{Arc, PoisonError};
use std::time::Duration;

use redis::streams::{StreamAutoClaimReply, StreamId, StreamRangeReply, StreamReadReply};
use roomkit::{DeliveryItem, DeliveryItemStatus, DequeueOptions, RoomKitError};
use tokio::time::Instant;

use super::{Claim, Queue, failed};

fn decode(entry: &StreamId) -> Result<Option<DeliveryItem>, RoomKitError> {
    entry
        .get::<Vec<u8>>("data")
        .map(|data| {
            serde_json::from_slice(&data)
                .map_err(|_| RoomKitError::Value("Invalid Redis delivery item".into()))
        })
        .transpose()
}

impl Queue {
    async fn promote(&self, count: usize) -> Result<Option<Duration>, RoomKitError> {
        let times: Vec<i64> = redis::cmd("EVAL")
            .arg(include_str!("promote.lua"))
            .arg(2)
            .arg(&self.delayed)
            .arg(&self.pending)
            .arg(count)
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)?;
        Ok(times
            .get(1)
            .map(|ms| Duration::from_millis(u64::try_from(*ms).unwrap_or(0).max(10))))
    }

    async fn reclaim(&self, worker: &str, count: usize) -> Result<Vec<StreamId>, RoomKitError> {
        let mut cursor = self.cursor.lock().await;
        let batch: StreamAutoClaimReply = redis::cmd("XAUTOCLAIM")
            .arg(&self.pending)
            .arg(&self.options.group_name)
            .arg(worker)
            .arg(self.idle_ms)
            .arg(&*cursor)
            .arg("COUNT")
            .arg(count)
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)?;
        *cursor = batch.next_stream_id;
        Ok(batch.claimed)
    }

    // A blocking read must never hold up the connection renewing another claim.
    async fn read(
        &self,
        worker: &str,
        count: usize,
        wait: Duration,
        reader: &mut redis::aio::MultiplexedConnection,
    ) -> Result<Vec<StreamId>, RoomKitError> {
        let mut cmd = redis::cmd("XREADGROUP");
        cmd.arg("GROUP")
            .arg(&self.options.group_name)
            .arg(worker)
            .arg("COUNT")
            .arg(count);
        if !wait.is_zero() {
            cmd.arg("BLOCK").arg(wait.as_millis().max(1));
        }
        let batch: Option<StreamReadReply> = cmd
            .arg("STREAMS")
            .arg(&self.pending)
            .arg(">")
            .query_async(reader)
            .await
            .map_err(failed)?;
        Ok(batch
            .and_then(|b| b.keys.into_iter().next())
            .map(|k| k.ids)
            .unwrap_or_default())
    }

    pub(super) async fn take(
        self: &Arc<Self>,
        worker: &str,
        options: DequeueOptions,
    ) -> Result<Vec<DeliveryItem>, RoomKitError> {
        let count = options.batch_size;
        if count == 0 {
            return Ok(Vec::new());
        }
        let started = Instant::now();
        self.group().await?;
        let mut reader = None;
        loop {
            let due = self.promote(count).await?;
            let mut entries = self.reclaim(worker, count).await?;
            if entries.is_empty() {
                let socket = match &mut reader {
                    Some(socket) => socket,
                    None => reader.insert(self.server.reader().await?),
                };
                let slice = options
                    .timeout
                    .saturating_sub(started.elapsed())
                    .min(Duration::from_secs(1));
                entries = self
                    .read(worker, count, due.map_or(slice, |d| d.min(slice)), socket)
                    .await?;
            }
            if !entries.is_empty() {
                return self.track(worker, entries).await;
            }
            if started.elapsed() >= options.timeout {
                return Ok(vec![]);
            }
        }
    }

    async fn track(
        self: &Arc<Self>,
        worker: &str,
        entries: Vec<StreamId>,
    ) -> Result<Vec<DeliveryItem>, RoomKitError> {
        let mut batch = Vec::new();
        for entry in entries {
            let Some(mut item) = decode(&entry)? else {
                tracing::warn!("Skipping a Redis delivery entry without data");
                redis::cmd("XACK")
                    .arg(&self.pending)
                    .arg(&self.options.group_name)
                    .arg(entry.id)
                    .query_async::<()>(&mut self.server.commands().await?)
                    .await
                    .map_err(failed)?;
                continue;
            };
            item.status = DeliveryItemStatus::InProgress;
            item.worker_id = Some(worker.into());
            batch.push((entry.id, item));
        }
        // Install the entire batch only after decoding it. Never renew claims
        // the caller did not receive because of a later malformed entry.
        let mut claims = self.claims();
        let mut items = Vec::with_capacity(batch.len());
        for (entry, item) in batch {
            claims.insert(
                item.id.clone(),
                Claim {
                    entry,
                    worker: worker.into(),
                    item: item.clone(),
                },
            );
            items.push(item);
        }
        if !items.is_empty() {
            self.start_renewal();
        }
        Ok(items)
    }

    fn start_renewal(self: &Arc<Self>) {
        let mut task = self.renewal.lock().unwrap_or_else(PoisonError::into_inner);
        if task.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let interval = Duration::from_millis(self.idle_ms) / 3;
        *task = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let Some(queue) = weak.upgrade() else { break };
                if queue.renew().await.is_err() {
                    tracing::warn!("Failed to renew Redis delivery leases");
                }
            }
        }));
    }

    async fn renew(&self) -> Result<(), RoomKitError> {
        let mut pipeline = redis::pipe();
        {
            let claims = self.claims();
            if claims.is_empty() {
                return Ok(());
            }
            for claim in claims.values() {
                pipeline
                    .cmd("EVAL")
                    .arg(include_str!("renew.lua"))
                    .arg(1)
                    .arg(&self.pending)
                    .arg(&self.options.group_name)
                    .arg(&claim.entry)
                    .arg(&claim.worker)
                    .ignore();
            }
        }
        pipeline
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)
    }

    pub(super) async fn dead_letters(
        &self,
        limit: usize,
    ) -> Result<Vec<DeliveryItem>, RoomKitError> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let entries: StreamRangeReply = redis::cmd("XREVRANGE")
            .arg(&self.dead)
            .arg("+")
            .arg("-")
            .arg("COUNT")
            .arg(limit)
            .query_async(&mut self.server.commands().await?)
            .await
            .map_err(failed)?;
        entries
            .ids
            .iter()
            .filter_map(|entry| decode(entry).transpose())
            .collect()
    }
}
