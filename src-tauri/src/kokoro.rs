//! The local read-aloud engine: Kokoro 82M through ONNX Runtime, entirely on the machine.
//!
//! The model is loaded once and kept warm for the process — first synthesis pays the session
//! cost, later ones are near real-time. Every failure here is a `String` for the dispatcher:
//! a missing or corrupt model is the ordinary "fall back to the Windows voice" path, never a
//! dialog.

use crate::llm::Settings;
use crate::tts;
use kokoro_en::KokoroTts;
use std::sync::Mutex;

/// The warm engine, built on the first local request. `KokoroTts` is `Send + Sync`; the mutex
/// serializes synthesis, which is what we want — replies speak one at a time anyway.
static ENGINE: Mutex<Option<KokoroTts>> = Mutex::new(None);

/// A 400-character reply can stretch past a minute of audio, and this WAV is self-generated, not
/// bytes from a remote endpoint, so the cloud player's 2 MB guard does not apply. 8 MB of base64
/// is about 80 seconds of 24 kHz mono 16-bit — more than the excerpt can produce.
const MAX_LOCAL_AUDIO: usize = 8 * 1024 * 1024;

const DEFAULT_VOICE: &str = "af_heart";

/// Synthesizes `text` with the saved Kokoro model and voice, returned as a WAV the renderer can
/// play through the same blob-URL path a cloud reply takes.
pub fn synth(text: &str, settings: &Settings) -> Result<tts::Audio, String> {
    let model = settings.kokoro_model.trim();
    if model.is_empty() {
        return Err("the local voice is not installed".into());
    }
    if !std::path::Path::new(model).is_file() {
        return Err("the local voice model file is missing".into());
    }
    let voices = settings.kokoro_voices_dir.trim();
    if voices.is_empty() {
        return Err("the local voice folder is not set".into());
    }
    let name = match settings.voice_local_name.trim() {
        "" => DEFAULT_VOICE,
        voice => voice,
    };
    if !std::path::Path::new(voices).join(format!("{name}.bin")).is_file() {
        return Err(format!("the voice {name} is not downloaded"));
    }
    // The execution provider is read when the session is built, so this pin has to land before
    // the first `KokoroTts::new`. `NOVA_KOKORO_PROVIDER` lets an experimental user ask for
    // DirectML or CUDA explicitly; CPU is the deterministic default.
    if std::env::var_os("NOVA_KOKORO_PROVIDER").is_none() {
        std::env::set_var("KOKORO_ORT_PROVIDER", "cpu");
    }
    let engine = engine(model, voices)?;
    // The caller is already on a blocking thread; blocking here keeps the async runtime's
    // workers free for everything else the app does.
    let built = engine.as_ref().expect("the engine is built before synthesis");
    let (samples, _took) = tauri::async_runtime::block_on(built.synth(text, name))
        .map_err(|error| format!("the local voice could not speak: {error}"))?;
    tts::audio(&wav(&samples), "audio/wav", MAX_LOCAL_AUDIO)
}

/// The cached session, or a freshly built one that stays cached. A build failure is reported but
/// not remembered, so the next reply retries (the user may have just finished the download).
fn engine(
    model: &str,
    voices: &str,
) -> Result<std::sync::MutexGuard<'static, Option<KokoroTts>>, String> {
    let mut cached = ENGINE.lock().map_err(|_| "the local voice engine stopped".to_string())?;
    if cached.is_none() {
        let built = tauri::async_runtime::block_on(KokoroTts::new(model, voices))
            .map_err(|error| format!("the local voice could not load: {error}"))?;
        *cached = Some(built);
    }
    Ok(cached)
}

/// 24 kHz mono 16-bit little-endian PCM is the WAV layout `wav_from_pcm` describes, and what
/// Kokoro's f32 samples become.
fn pcm(samples: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        bytes.extend_from_slice(&((clamped * 32_767.0) as i16).to_le_bytes());
    }
    bytes
}

/// Kokoro emits bare f32 samples; the renderer needs a complete RIFF/WAVE file, not PCM bytes
/// with an `audio/wav` label.
fn wav(samples: &[f32]) -> Vec<u8> {
    tts::wav_from_pcm(&pcm(samples))
}

#[cfg(test)]
mod tests {
    use super::{pcm, wav};

    #[test]
    fn samples_become_little_endian_i16_and_never_clip() {
        assert_eq!(pcm(&[0.0]), [0, 0]);
        assert_eq!(pcm(&[1.0]), 32_767i16.to_le_bytes());
        assert_eq!(pcm(&[-1.0]), (-32_767i16).to_le_bytes());
        // Out-of-range input clamps instead of wrapping into garbage.
        assert_eq!(pcm(&[2.0]), 32_767i16.to_le_bytes());
        assert_eq!(pcm(&[-3.0]), (-32_767i16).to_le_bytes());
        assert_eq!(pcm(&[0.5, -0.5]), [0xFF, 0x3F, 0x01, 0xC0]);
    }

    #[test]
    fn samples_are_delivered_as_a_complete_wav() {
        let bytes = wav(&[0.5, -0.5]);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 24_000);
        assert_eq!(&bytes[44..], &pcm(&[0.5, -0.5]));
    }

}
