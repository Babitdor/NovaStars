//! One ONNX Runtime environment for the whole process.
//!
//! `ort` rc.15 allows exactly one environment per process. Nova loads two in-process models
//! (Kokoro for read-aloud and Canary for dictation), and either may be first depending on what
//! the user does. Both vendored model crates call this module instead of racing `ort::init()`.

use ort::environment::Environment;
use std::sync::{Mutex, OnceLock};

static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
/// Serialises the first call so two model loads cannot both observe an empty slot and then make
/// `ort::init()` fail with "only one environment is allowed per process".
static INIT: Mutex<()> = Mutex::new(());

pub fn environment() -> Result<&'static Environment, String> {
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let _guard = INIT
        .lock()
        .map_err(|_| "the ONNX environment lock was poisoned")?;
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let environment = ort::init()
        .with_name("nova")
        .build()
        .map_err(|error| format!("Couldn't start ONNX Runtime: {error}"))?;
    Ok(ENVIRONMENT.get_or_init(|| environment))
}
