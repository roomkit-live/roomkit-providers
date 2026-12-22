use roomkit::{DeliveryItem, DeliveryItemStatus};

use super::{Answer, Queue, failed};

pub(super) enum Action {
    Ack,
    Retry(Option<String>),
    Bury(String),
}

impl Queue {
    fn replacement(&self, item: &mut DeliveryItem, action: Action) -> Option<String> {
        item.worker_id = None;
        let error = match action {
            Action::Ack => return None,
            Action::Bury(error) => error,
            Action::Retry(error) => {
                item.retry_count = item.retry_count.saturating_add(1);
                if item.retry_count <= item.max_retries {
                    item.status = DeliveryItemStatus::Pending;
                    item.error = error;
                    let power = i32::try_from((item.retry_count - 1).min(64)).unwrap_or(64);
                    let seconds = (self.options.retry_delay.as_secs_f64() * 2.0_f64.powi(power))
                        .min(self.options.max_retry_delay.as_secs_f64());
                    return Some(format!("{:.0}", seconds * 1000.0));
                }
                error
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "max retries exceeded".into())
            }
        };
        item.status = DeliveryItemStatus::DeadLetter;
        item.error = Some(error);
        Some(String::new())
    }

    pub(super) fn settle<'a>(&'a self, id: &'a str, action: Action) -> Answer<'a, ()> {
        Box::pin(async move {
            let Some(mut claim) = self.claims().get(id).cloned() else {
                return Ok(());
            };
            let delay = self.replacement(&mut claim.item, action);
            let payload = delay
                .as_ref()
                .map(|_| serde_json::to_vec(&claim.item))
                .transpose()?
                .unwrap_or_default();
            let (target, cap) = match delay.as_deref() {
                None => (&self.pending, 0),
                Some("") => (&self.dead, self.options.max_dead_letter_size),
                Some(_) => (&self.delayed, 0),
            };
            redis::cmd("EVAL")
                .arg(include_str!("transition.lua"))
                .arg(2)
                .arg(&self.pending)
                .arg(target)
                .arg(&self.options.group_name)
                .arg(&claim.entry)
                .arg(&claim.worker)
                .arg(payload)
                .arg(cap)
                .arg(delay.unwrap_or_default())
                .query_async::<i32>(&mut self.server.commands().await?)
                .await
                .map_err(failed)?;
            let mut claims = self.claims();
            if claims
                .get(id)
                .is_some_and(|active| active.entry == claim.entry && active.worker == claim.worker)
            {
                claims.remove(id);
            }
            Ok(())
        })
    }
}
