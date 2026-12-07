//! Share the process-wide ONNX Runtime environment across local model instances.
use ort::environment::Environment;
use std::sync::Mutex;

/// Get the environment used by RoomKit's ONNX providers.
///
/// # Errors
/// ONNX Runtime could not initialize the process environment.
pub fn environment() -> ort::Result<Environment> {
    static ENV: Mutex<Option<Environment>> = Mutex::new(None);
    let mut env = ENV
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = env.as_ref() {
        return Ok(existing.clone());
    }
    Ok(env.insert(ort::init().build()?).clone())
}
