use base64::Engine;
use canary_rs::{Canary, ExecutionConfig};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Loading Canary costs a couple of seconds and holds ~200 MB of weights, so the last folder is
/// kept in memory and reused until Setup points at another one.
static MODEL: OnceLock<Mutex<Option<CachedModel>>> = OnceLock::new();

struct CachedModel {
    folder: PathBuf,
    model: Canary,
}

/// Fills a blank folder from the app's own download, so push-to-talk survives a lost
/// settings.json without visiting Setup again. Saved settings and `NOVA_CANARY_MODEL` win.
pub fn resolve(settings: &mut crate::llm::Settings, data: Option<PathBuf>) {
    if !settings.canary_model.trim().is_empty() {
        return;
    }
    if let Some(folder) = data.map(|dir| dir.join("canary")) {
        if model_dir_valid(&folder) {
            settings.canary_model = folder.to_string_lossy().into_owned();
        }
    }
}

/// A usable folder has an encoder, a decoder and the tokenizer. Either the int8 export Nova
/// downloads or the full-precision one can be present; `canary-rs` prefers the full file.
pub fn model_dir_valid(folder: &Path) -> bool {
    let has = |names: &[&str]| names.iter().any(|name| folder.join(name).is_file());
    has(&["encoder-model.onnx", "encoder-model.int8.onnx"])
        && has(&["decoder-model.onnx", "decoder-model.int8.onnx"])
        && folder.join("vocab.txt").is_file()
}

fn load(folder: &Path) -> Result<Canary, String> {
    let cache = MODEL.get_or_init(|| Mutex::new(None));
    let mut cached = cache
        .lock()
        .map_err(|_| "The Canary model cache was poisoned.")?;
    if let Some(model) = cached.as_ref() {
        if model.folder == folder {
            return Ok(model.model.clone());
        }
    }
    let config = ExecutionConfig::new().with_threads(1, 4);
    let model = Canary::from_pretrained(folder, Some(config))
        .map_err(|e| format!("Canary couldn't load its model: {e}"))?;
    *cached = Some(CachedModel {
        folder: folder.to_path_buf(),
        model: model.clone(),
    });
    Ok(model)
}

/// The recording boundary the command and the manual integration test share: validate the WAV,
/// hand it to the cached model, and return trimmed text.
pub(crate) fn transcribe(folder: &Path, bytes: &[u8]) -> Result<String, String> {
    if !model_dir_valid(folder) {
        return Err("Download Canary 180M Flash in Setup, or set its model folder.".into());
    }
    if bytes.len() < 3244 || bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("Hold the voice button a little longer.".into());
    }
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let input = temp.path().join("voice.wav");
    std::fs::write(&input, bytes).map_err(|e| e.to_string())?;
    let model = load(folder)?;
    let result = model
        .transcribe_file(&input, "en", "en")
        .map_err(|e| format!("Canary couldn't transcribe: {e}"))?;
    let text = result.text.trim();
    if text.is_empty() {
        return Err("Canary didn't detect speech.".into());
    }
    Ok(text.chars().take(2000).collect())
}

#[tauri::command]
pub async fn transcribe_voice(app: tauri::AppHandle, wav: String) -> Result<String, String> {
    if wav.len() > 1_300_000 {
        return Err("Voice recordings are limited to 30 seconds.".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(wav)
        .map_err(|e| e.to_string())?;
    let settings = crate::current_settings(&app);
    tauri::async_runtime::spawn_blocking(move || {
        transcribe(Path::new(settings.canary_model.trim()), &bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::{model_dir_valid, transcribe};
    use std::path::Path;

    #[test]
    fn a_complete_model_folder_is_required() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!model_dir_valid(dir.path()));
        std::fs::write(dir.path().join("encoder-model.int8.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("decoder-model.int8.onnx"), b"x").unwrap();
        assert!(!model_dir_valid(dir.path()));
        std::fs::write(dir.path().join("vocab.txt"), b"<unk> 0").unwrap();
        assert!(model_dir_valid(dir.path()));
    }

    #[test]
    fn the_full_precision_export_is_also_accepted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("encoder-model.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("decoder-model.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("vocab.txt"), b"<unk> 0").unwrap();
        assert!(model_dir_valid(dir.path()));
    }

    #[test]
    #[ignore = "needs NOVA_CANARY_MODEL and NOVA_CANARY_WAV"]
    fn canary_transcribes_a_live_recording() {
        let folder = std::env::var("NOVA_CANARY_MODEL").unwrap();
        let wav = std::env::var("NOVA_CANARY_WAV").unwrap();
        let bytes = std::fs::read(wav).unwrap();
        let text = transcribe(Path::new(&folder), &bytes).unwrap();
        println!("canary: {text}");
        assert!(text.len() > 5, "{text}");
        assert!(!text.contains("<|"), "{text}");
    }
}
