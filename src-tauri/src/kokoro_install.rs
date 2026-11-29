//! First-run local voice: fetch the Kokoro 82M ONNX model and three voice packs into the app's
//! data folder so the Local read-aloud engine works offline after one download.
//!
//! Sizes and digests are pinned from the Hugging Face LFS metadata (the `lfs.oid` sha256 each
//! file publishes), so a truncated or tampered download never reaches settings.json. Re-pin them
//! from the repo's tree API if the commit ever moves.

use crate::llm::Settings;
use crate::whisper_install::{fetch, Checksum};
use std::path::{Path, PathBuf};
use tauri::AppHandle;

/// The Kokoro download reports on its own event so it never overwrites the whisper progress line.
const EVENT: &str = "nova-kokoro";

/// The official ONNX export of Kokoro v1.0. `resolve/main` follows the branch the way whisper's
/// pinned release tag follows its build.
const BASE: &str = "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/main";

/// int8 quantization is the smallest CPU-native variant: 92 361 116 bytes (88 MiB). The f16
/// mixes run through fp32 emulation on ORT's CPU provider, so int8 is both smaller and faster.
const MODEL: (&str, &str, Checksum) = (
    "model_quantized.onnx",
    "onnx/model_quantized.onnx",
    Checksum {
        sha256: "fbae9257e1e05ffc727e951ef9b9c98418e6d79f1c9b6b13bd59f5c9028a1478",
        size: 92_361_116,
    },
);

/// Style embeddings, one 522 240-byte file per voice. `af_heart` is Kokoro's flagship voice and
/// the default; the other two give the panel a real choice without shipping all 54.
const VOICES: [(&str, &str, Checksum); 3] = [
    (
        "af_heart.bin",
        "voices/af_heart.bin",
        Checksum {
            sha256: "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b",
            size: 522_240,
        },
    ),
    (
        "af_bella.bin",
        "voices/af_bella.bin",
        Checksum {
            sha256: "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b",
            size: 522_240,
        },
    ),
    (
        "am_adam.bin",
        "voices/am_adam.bin",
        Checksum {
            sha256: "162b035ed91cfc48b6046982184c645f72edcdd1b82843347f605d7bf7b15716",
            size: 522_240,
        },
    ),
];

/// `<app data>/kokoro`, next to `settings.json` so the download is findable and deletable.
fn home(app: &AppHandle) -> Result<PathBuf, String> {
    crate::data_dir(app).map(|dir| dir.join("kokoro"))
}

/// Fetches whatever is missing, saves both paths and returns the settings for Setup to show.
/// Idempotent: existing, verified files are left alone, so a second click costs nothing. Emits
/// `nova-kokoro` with `{ step, done, total }` while it downloads.
#[tauri::command]
pub async fn download_kokoro(app: AppHandle) -> Result<Settings, String> {
    let folder = home(&app)?;
    let worker = app.clone();
    let target = folder.clone();
    tauri::async_runtime::spawn_blocking(move || install(&worker, &target))
        .await
        .map_err(|e| e.to_string())??;
    let path = crate::settings_path(&app)?;
    let mut settings: Settings = crate::read_or_default(path.clone());
    settings.kokoro_model = folder.join(MODEL.0).to_string_lossy().into_owned();
    settings.kokoro_voices_dir = folder.join("voices").to_string_lossy().into_owned();
    crate::write_atomic(path, &settings)?;
    Ok(settings)
}

fn install(app: &AppHandle, home: &Path) -> Result<(), String> {
    let voices = home.join("voices");
    for dir in [home, &voices] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    let model = home.join(MODEL.0);
    if !model.is_file() {
        fetch(app, &format!("{BASE}/{}", MODEL.1), &model, "model", EVENT, Some(&MODEL.2))?;
    }
    for (name, url, checksum) in VOICES.iter() {
        let target = voices.join(name);
        if !target.is_file() {
            fetch(app, &format!("{BASE}/{url}"), &target, name, EVENT, Some(checksum))?;
        }
    }
    Ok(())
}
