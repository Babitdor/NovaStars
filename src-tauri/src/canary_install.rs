//! First-run dictation setup: fetch the int8 Canary 180M Flash ONNX export into the app's data
//! folder so push-to-talk works on a machine with nothing installed.
//!
//! The two model files and the vocabulary are pinned from the Hugging Face LFS metadata (the
//! `lfs.oid` sha256 each file publishes), so a truncated or tampered download never reaches
//! settings.json. Re-pin them from the repo's tree API if the export ever moves.

use crate::download::{fetch, Checksum};
use crate::llm::Settings;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const BASE: &str = "https://huggingface.co/istupakov/canary-180m-flash-onnx/resolve/main";
/// The push-to-talk progress event the panel listens on.
pub(crate) const EVENT: &str = "nova-canary";

/// `(file name, progress step, checksum)`. int8 is the CPU-native export: 128 MiB encoder +
/// 76 MiB decoder + a 54 KiB vocabulary, about 203 MiB total.
const FILES: [(&str, &str, Checksum); 3] = [
    (
        "encoder-model.int8.onnx",
        "encoder",
        Checksum {
            sha256: "996d1c89e6cbc891a7c88bf410884c178ffa474f7b13084522ac74a5e144cc81",
            size: 133_710_896,
        },
    ),
    (
        "decoder-model.int8.onnx",
        "decoder",
        Checksum {
            sha256: "9dd9c447872088c912e916d73751f9621a54085d5bc46788454fe904db51a914",
            size: 79_520_211,
        },
    ),
    (
        "vocab.txt",
        "vocab",
        Checksum {
            sha256: "2dae6fc7815f9640645e0c765522b278ee0cef49b482d91f6913e334628d3e77",
            size: 53_555,
        },
    ),
];

/// `<app data>/canary`, next to `settings.json` so the download is findable and deletable.
fn home(app: &AppHandle) -> Result<PathBuf, String> {
    crate::data_dir(app).map(|dir| dir.join("canary"))
}

/// Fetches whatever is missing, saves the folder and returns the settings for Setup to show.
/// Idempotent: a file at the published size is left alone, so a second click costs nothing.
/// Emits `nova-canary` with `{ step, done, total }` while it downloads.
#[tauri::command]
pub async fn download_canary(app: AppHandle) -> Result<Settings, String> {
    let folder = home(&app)?;
    let worker = app.clone();
    let target = folder.clone();
    tauri::async_runtime::spawn_blocking(move || install(&worker, &target))
        .await
        .map_err(|e| e.to_string())??;
    let path = crate::settings_path(&app)?;
    let mut settings: Settings = crate::read_or_default(path.clone());
    settings.canary_model = folder.to_string_lossy().into_owned();
    crate::write_atomic(path, &settings)?;
    // Configure now instead of at the next Save: the hooks only install once a model is set, so
    // without this the first Ctrl+Alt+V after a download would do nothing.
    #[cfg(windows)]
    crate::desktop::configure_voice(&settings.clone().with_env());
    Ok(settings)
}

fn install(app: &AppHandle, home: &Path) -> Result<(), String> {
    std::fs::create_dir_all(home)
        .map_err(|e| format!("Couldn't create {}: {e}", home.display()))?;
    for (name, step, check) in FILES.iter() {
        let target = home.join(name);
        if target
            .metadata()
            .map(|meta| meta.is_file() && meta.len() == check.size)
            .unwrap_or(false)
        {
            continue;
        }
        // A file at the wrong size is a failed earlier attempt; the rename in `fetch` cannot
        // replace it on Windows.
        let _ = std::fs::remove_file(&target);
        fetch(
            app,
            &format!("{BASE}/{name}"),
            &target,
            step,
            EVENT,
            Some(check),
        )?;
    }
    Ok(())
}
