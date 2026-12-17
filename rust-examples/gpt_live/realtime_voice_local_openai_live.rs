//! Start the local order-status conversation with a headset and `OPENAI_API_KEY`.
#![expect(
    clippy::print_stdout,
    reason = "the example shows when to speak and which order was looked up"
)]

mod headset;
mod hosted;
mod order_conversation;
mod orders;

#[tokio::main]
async fn main() -> Result<(), roomkit::ChannelError> {
    order_conversation::run(
        roomkit_providers_openai::live::OpenAILiveProvider::new(hosted::config()?)?,
        headset::voice_options(),
    )
    .await
}
