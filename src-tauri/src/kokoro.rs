//! The local read-aloud engine: Kokoro 82M through ONNX Runtime, entirely on the machine.
//!
//! The model is loaded once and kept warm for the process — first synthesis pays the session
//! cost, later ones are near real-time. Every failure here is a `String` for the dispatcher:
//! a missing or corrupt model is the ordinary "fall back to the Windows voice" path, never a
//! dialog.

use crate::llm::Settings;
use crate::tts;
use kokoro_en::KokoroTts;
use std::collections::HashMap;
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
    apply_pronunciations(&settings.pronunciations);
    let engine = engine(model, voices)?;
    // The caller is already on a blocking thread; blocking here keeps the async runtime's
    // workers free for everything else the app does.
    let built = engine.as_ref().expect("the engine is built before synthesis");
    let (samples, _took) = tauri::async_runtime::block_on(built.synth(text, name))
        .map_err(|error| format!("the local voice could not speak: {error}"))?;
    tts::audio(&wav(trim_silence(&samples)), "audio/wav", MAX_LOCAL_AUDIO)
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

/// Parses the user's list (`word = respelling` or `word = /ipa/`) into word → IPA. A respelling
/// is read by Kokoro itself, so "bah bit door" sounds exactly like those three words.
pub(crate) fn parse_pronunciations(list: &str, phonemize: impl Fn(&str) -> Option<String>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in list.lines().take(200) {
        let Some((word, say)) = line.split_once('=').or_else(|| line.split_once(':')) else { continue };
        let (word, say) = (word.trim(), say.trim());
        if word.is_empty() || word.contains(char::is_whitespace) || say.is_empty() || say.len() > 200 {
            continue;
        }
        let ipa = match say.strip_prefix('/').and_then(|rest| rest.strip_suffix('/')) {
            Some(ipa) => Some(ipa.trim().to_string()),
            None => phonemize(say),
        };
        if let Some(ipa) = ipa.map(|ipa| ipa.trim_end_matches(['.', ',', '!', '?', ' ']).to_string()).filter(|ipa| !ipa.is_empty()) {
            map.insert(word.to_string(), ipa);
        }
    }
    map
}

/// Hands the list to Kokoro when it changed since the last sentence.
fn apply_pronunciations(list: &str) {
    static APPLIED: Mutex<Option<String>> = Mutex::new(None);
    let Ok(mut applied) = APPLIED.lock() else { return };
    if applied.as_deref() == Some(list) {
        return;
    }
    kokoro_en::set_user_lexicon(HashMap::new());
    let map = parse_pronunciations(list, |say| kokoro_en::g2p(say, false).ok());
    kokoro_en::set_user_lexicon(map);
    *applied = Some(list.to_string());
}

/// Kokoro pads each clip with silence; trimmed to a short, even edge so streamed sentences join
/// like speech instead of stopping and starting. The renderer adds the pause between them.
fn trim_silence(samples: &[f32]) -> &[f32] {
    const THRESHOLD: f32 = 0.006;
    const KEEP: usize = 24_000 * 40 / 1000; // 40 ms of edge
    let first = samples.iter().position(|s| s.abs() > THRESHOLD);
    let last = samples.iter().rposition(|s| s.abs() > THRESHOLD);
    match (first, last) {
        (Some(first), Some(last)) => &samples[first.saturating_sub(KEEP)..(last + KEEP + 1).min(samples.len())],
        _ => samples,
    }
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
    use super::{parse_pronunciations, pcm, trim_silence, wav};

    #[test]
    fn the_pronunciation_list_reads_respellings_and_raw_ipa() {
        let list = "Babitdor = bah bit door
Nova: /ˈnoʊvə/
# a comment line has no equals sign
two words = no
empty =";
        let map = parse_pronunciations(list, |say| Some(format!("<{say}>.")));
        assert_eq!(map.get("Babitdor").map(String::as_str), Some("<bah bit door>"));
        assert_eq!(map.get("Nova").map(String::as_str), Some("ˈnoʊvə"));
        assert_eq!(map.len(), 2);
    }

    #[test]
    #[ignore = "uses the installed Kokoro model from settings.json; writes a WAV to NOVA_TTS_OUT"]
    fn live_kokoro_reads_a_name_as_a_word() {
        use base64::Engine;
        let path = format!("{}\\com.novacode.novastars\\settings.json", std::env::var("APPDATA").unwrap_or_default());
        let settings: crate::llm::Settings = serde_json::from_str(&std::fs::read_to_string(path).expect("settings.json")).unwrap();
        let text = std::env::var("NOVA_TTS_TEXT").unwrap_or_else(|_| "Hi Babitdor, your report is ready.".into());
        let audio = super::synth(&text, &settings).expect("Kokoro should speak");
        let bytes = base64::engine::general_purpose::STANDARD.decode(audio.base64).unwrap();
        let seconds = (bytes.len() - 44) as f64 / 48_000.0;
        println!("{text:?}: {seconds:.2} s of audio");
        if let Ok(out) = std::env::var("NOVA_TTS_OUT") {
            std::fs::write(&out, &bytes).unwrap();
            println!("wrote {out}");
        }
        // Spelled letter by letter, this sentence runs far longer; read as words it's short.
        assert!(seconds > 0.8 && seconds < 4.5, "{seconds} s");
    }

    #[test]
    fn clips_lose_their_dead_air_but_keep_a_short_edge() {
        let mut samples = vec![0.0; 24_000];
        samples.extend(vec![0.5; 100]);
        samples.extend(vec![0.0; 24_000]);
        let trimmed = trim_silence(&samples);
        assert_eq!(trimmed.len(), 100 + 2 * 960);
        assert_eq!(trim_silence(&[0.0; 10]).len(), 10, "all-silent audio is left as is");
    }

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
