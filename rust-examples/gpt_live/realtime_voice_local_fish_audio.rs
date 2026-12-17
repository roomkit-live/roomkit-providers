//! Try Fish Audio with a headset and the order lookup tool.
#![expect(
    clippy::print_stdout,
    reason = "the example reports call state and demo lookups"
)]

mod fish;
mod headset;
mod order_conversation;
mod orders;

use roomkit_providers_fish_audio::FishAudioRealtimeProvider;

#[tokio::main]
async fn main() -> Result<(), roomkit::ChannelError> {
    let provider = FishAudioRealtimeProvider::new(fish::config()?)?;
    let mut options = headset::voice_options();
    options.voice = fish::voice();
    order_conversation::run(provider, options).await
}
