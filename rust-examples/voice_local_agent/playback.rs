//! Run delivery and synthesis together, keeping the echo reference current.
use super::{conversation::Conversation, output::Text};
use futures_util::{StreamExt, TryStreamExt};
use roomkit::{ChannelError, DeliveryHandle};
use std::future::Future;
/// Run delivery while forwarding text to the speech output.
pub(super) async fn deliver<F>(
    room: &Conversation,
    handle: &DeliveryHandle,
    mut text: Text<'static>,
    speak: impl FnOnce(Text<'static>) -> F,
) -> Result<(), ChannelError>
where
    F: Future<Output = Result<(), ChannelError>>,
{
    // An unconditional reply can open the TTS connection during generation.
    // With a speaking policy, wait for text so silent turns never start synthesis.
    let speech = async {
        if room.has_speak_policy() {
            let Some(first) = text.try_next().await? else {
                return Ok(());
            };
            text = futures_util::stream::iter([Ok(first)]).chain(text).boxed();
        }
        speak(text).await
    };
    tokio::try_join!(room.answer(handle), speech)?;
    Ok(())
}
