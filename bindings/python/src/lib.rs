//! Optional `CPython` bindings; what a provider sends and reads stays in
//! the Rust provider crates.
//!
//! The module is `roomkit_providers._native`, private to the Python
//! package, which wraps it: JSON text crosses both ways in the contract's
//! forms, a failure crosses as the package's exception, and every call
//! that waits returns an awaitable.
//!
//! One class holds any provider of the contract (`provider`), with its
//! stream (`stream`): the crossing, cancellation, the interpreter's exit
//! and a forked process are written there once. So is every entry Python
//! calls for a vendor (`vendor`): a provider's own part is a module of
//! `vendors`, its configuration and how it is built.

use pyo3::prelude::*;

mod agc;
mod agent_media;
mod audio_telemetry;
mod av;
mod buzz;
mod buzz_vendor;
mod classifier;
mod discord;
mod discord_vendor;
mod duplex;
mod dynamic;
mod email;
mod email_vendor;
mod errors;
mod fish_atd;
mod fork;
mod http;
mod http_vendor;
mod image;
mod image_vendor;
mod local_models;
mod media;
mod messenger;
mod messenger_vendor;
mod model_library;
mod provider;
mod rcs;
mod rcs_vendor;
mod realtime;
mod redis;
mod remote_vision;
mod runtime;
mod sms;
mod sms_vendor;
mod store;
mod stream;
mod stt;
mod teams;
mod teams_vendor;
mod telegram;
mod telegram_vendor;
mod telemetry;
#[cfg(feature = "testing")]
mod testing;
#[cfg(feature = "testing")]
mod testing_email;
#[cfg(feature = "testing")]
mod testing_image;
#[cfg(feature = "testing")]
mod testing_messenger;
#[cfg(feature = "testing")]
mod testing_rcs;
#[cfg(feature = "testing")]
mod testing_sms;
#[cfg(feature = "testing")]
mod testing_telegram;
mod tokens;
mod transport;
mod tts;
mod tts_input;
#[cfg(feature = "testing")]
mod tts_peer;
mod vendor;
mod vendors;
mod vision;
mod voice_library;
mod wake;
mod whatsapp_personal;

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    runtime::install(module)?;
    local_models::install(module)?;
    module.add_class::<agc::GainController>()?;
    av::add_classes(module)?;
    module.add_class::<wake::Detector>()?;
    module.add_class::<duplex::DuplexCpp>()?;
    module.add_class::<audio_telemetry::Track>()?;
    module.add("_engines", vendors::ENGINES.to_vec())?;
    module.add_class::<provider::PythonProvider>()?;
    module.add_class::<model_library::Download>()?;
    module.add_class::<store::PythonSqlite>()?;
    module.add_class::<store::PythonPostgres>()?;
    module.add_class::<store::PostgresConnection>()?;
    module.add_class::<store::PythonLock>()?;
    module.add_class::<store::PythonLocks>()?;
    module.add_class::<store::PythonKnowledge>()?;
    module.add_class::<telemetry::Registry>()?;
    module.add_class::<redis::Turns>()?;
    module.add_class::<redis::Status>()?;
    module.add_class::<redis::Realtime>()?;
    module.add_class::<redis::Subscription>()?;
    module.add_class::<redis::Delivery>()?;
    module.add_class::<redis::Reader>()?;
    module.add_class::<redis::Writer>()?;
    module.add_class::<stream::PythonStream>()?;
    tokens::install(module)?;
    transport::install(module)?;
    module.add_class::<classifier::PythonClassifier>()?;
    module.add_class::<media::Media>()?;
    module.add_class::<stt::SttRecognizer>()?;
    module.add_class::<stt::recording::RecordingRecognizer>()?;
    module.add_class::<stt::SttInput>()?;
    module.add_function(wrap_pyfunction!(agent_media::agent_media, module)?)?;
    module.add_class::<fish_atd::Detector>()?;
    vision::register(module)?;
    remote_vision::register(module)?;
    module.add_class::<realtime::Provider>()?;
    module.add_class::<realtime::Session>()?;
    module.add_class::<tts::Synthesizer>()?;
    module.add_class::<voice_library::Library>()?;
    module.add_class::<tts::TtsStream>()?;
    vendor::register(module)?;
    image_vendor::register(module)?;
    email_vendor::register(module)?;
    sms_vendor::register(module)?;
    rcs_vendor::register(module)?;
    messenger_vendor::register(module)?;
    telegram_vendor::register(module)?;
    teams_vendor::register(module)?;
    http_vendor::register(module)?;
    discord_vendor::register(module)?;
    buzz_vendor::register(module)?;
    whatsapp_personal::register(module)?;
    #[cfg(feature = "testing")]
    testing::register(module)?;
    Ok(())
}
