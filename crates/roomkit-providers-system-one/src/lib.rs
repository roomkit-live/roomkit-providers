//! Typed System One wire format shared by decision model providers.
mod classifier;
mod response;
mod wire;
pub use classifier::{SystemOneClassifier, SystemOneClassifierOptions};
pub use response::answers;
pub use response::expected_answers;
pub use wire::request;
