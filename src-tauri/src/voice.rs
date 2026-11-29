use base64::Engine;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Smallest models first: push-to-talk trades accuracy for a cold start, and whisper.cpp cost
/// follows model size. Anything unlisted still works but ranks behind these.
const PREFERRED: [&str; 8] = [
    "ggml-tiny.en-q5_1.bin",
    "ggml-tiny-q5_1.bin",
    "ggml-tiny.en-q5_0.bin",
    "ggml-tiny-q5_0.bin",
    "ggml-base.en-q5_1.bin",
    "ggml-base-q5_1.bin",
    "ggml-tiny.en.bin",
    "ggml-tiny.bin",
];

const CLIS: [&str; 4] = [
    "whisper-cli.exe",
    "whisper-cpp.exe",
    "whisper.exe",
    "main.exe",
];

/// Fills blank whisper paths so push-to-talk works without visiting Setup. Saved settings and
/// the NOVA_WHISPER_* variables always win; detection only runs for whatever is still empty.
pub fn resolve(settings: &mut crate::llm::Settings) {
    if settings.whisper_cli.trim().is_empty() {
        if let Some(cli) = find_cli() {
            settings.whisper_cli = cli.to_string_lossy().into_owned();
        }
    }
    if settings.whisper_model.trim().is_empty() {
        let cli = PathBuf::from(settings.whisper_cli.trim());
        let cli = (!cli.as_os_str().is_empty()).then_some(cli.as_path());
        if let Some(model) = find_model(cli) {
            settings.whisper_model = model.to_string_lossy().into_owned();
        }
    }
}

fn find_cli() -> Option<PathBuf> {
    let path: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    // `main.exe` and `whisper.exe` are generic enough that only the install folders below get
    // to offer them; `PATH` must show a recognisably named whisper binary.
    if let Some(cli) = find_in(&path, &["whisper-cli.exe", "whisper.exe"]) {
        return Some(cli);
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile = PathBuf::from(profile);
        dirs.push(
            profile
                .join("whisper.cpp")
                .join("build")
                .join("bin")
                .join("Release"),
        );
        dirs.push(profile.join("whisper.cpp").join("build").join("bin"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        dirs.push(local.join("Programs").join("whisper.cpp"));
        dirs.push(local.join("whisper.cpp"));
    }
    dirs.push(PathBuf::from("C:\\whisper"));
    dirs.push(PathBuf::from("C:\\whisper.cpp\\build\\bin\\Release"));
    find_in(&dirs, &CLIS)
}

fn find_in(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    dirs.iter().find_map(|dir| {
        names
            .iter()
            .map(|name| dir.join(name))
            .find(|candidate| candidate.is_file())
    })
}

fn find_model(cli: Option<&Path>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = cli
        .and_then(Path::parent)
        .map(|dir| {
            vec![
                dir.join("models"),
                dir.join("..").join("models"),
                dir.join("..").join("..").join("models"),
            ]
        })
        .unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("whisper.cpp").join("models"));
    }
    dirs.push(PathBuf::from("C:\\whisper\\models"));
    dirs.push(PathBuf::from("models"));
    let mut found: Vec<(String, u64)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !name.starts_with("ggml-")
                || path.extension().and_then(|e| e.to_str()) != Some("bin")
            {
                continue;
            }
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(u64::MAX);
            found.push((path.to_string_lossy().into_owned(), size));
        }
    }
    found
        .into_iter()
        .min_by_key(|(path, size)| rank(path, *size))
        .map(|(path, _)| PathBuf::from(path))
}

/// Preference first, then size, so a stray 3 GB model never beats a quantized tiny one.
fn rank(path: &str, size: u64) -> (usize, u64) {
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let rank = PREFERRED
        .iter()
        .position(|preferred| *preferred == name)
        .unwrap_or(PREFERRED.len());
    (rank, size)
}

#[tauri::command]
pub async fn transcribe_voice(app: tauri::AppHandle, wav: String) -> Result<String, String> {
    if wav.len() > 1_300_000 {
        return Err("Voice recordings are limited to 30 seconds.".into());
    }
    let settings = crate::current_settings(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let model = settings.whisper_model.trim();
        if !std::path::Path::new(model).is_file() {
            return Err(
                "Install whisper.cpp (whisper-cli on PATH, or a ggml model in its models folder) or set the model in Setup."
                    .into(),
            );
        }
        let exe = settings.whisper_cli.trim();
        let exe = if exe.is_empty() { "whisper-cli" } else { exe };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(wav)
            .map_err(|e| e.to_string())?;
        if bytes.len() < 3244
            || bytes.get(..4) != Some(b"RIFF")
            || bytes.get(8..12) != Some(b"WAVE")
        {
            return Err("Hold the voice button a little longer.".into());
        }
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let input = temp.path().join("voice.wav");
        let output = temp.path().join("voice");
        std::fs::write(&input, bytes).map_err(|e| e.to_string())?;
        let mut command = Command::new(exe);
        command
            .arg("-m")
            .arg(model)
            .arg("-f")
            .arg(&input)
            .arg("-otxt")
            .arg("-of")
            .arg(&output)
            .args(["-t", "2"])
            .arg("-nt")
            .arg("-np");
        if let Some(vad) = std::env::var_os("NOVA_WHISPER_VAD") {
            if !std::path::Path::new(&vad).is_file() {
                return Err("NOVA_WHISPER_VAD must point to a local Silero GGML model.".into());
            }
            command.arg("--vad").arg("--vad-model").arg(vad);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let result = command
            .output()
            .map_err(|e| format!("Couldn't start whisper-cli: {e}"))?;
        if !result.status.success() {
            return Err(format!(
                "Whisper couldn't transcribe: {}",
                String::from_utf8_lossy(&result.stderr)
                    .chars()
                    .take(240)
                    .collect::<String>()
            ));
        }
        let text =
            std::fs::read_to_string(output.with_extension("txt")).map_err(|e| e.to_string())?;
        let text = text.trim();
        if text.is_empty() {
            return Err("Whisper didn't detect speech.".into());
        }
        Ok(text.chars().take(2000).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::rank;

    #[test]
    fn smallest_quantized_model_wins() {
        let tiny = rank("models/ggml-tiny.en-q5_1.bin", 32_000_000);
        assert!(tiny < rank("models/ggml-base.en-q5_1.bin", 60_000_000));
        assert!(tiny < rank("models/ggml-small-q5_1.bin", 190_000_000));
        assert!(tiny < rank("models/ggml-tiny.en.bin", 78_000_000));
    }

    #[test]
    fn detection_ignores_non_models_and_prefers_the_tiny_one() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models");
        std::fs::create_dir(&models).unwrap();
        std::fs::write(models.join("ggml-small-q5_1.bin"), vec![0u8; 4096]).unwrap();
        std::fs::write(models.join("ggml-tiny.en-q5_1.bin"), vec![0u8; 2048]).unwrap();
        std::fs::write(models.join("README.md"), b"notes").unwrap();
        let cli = dir.path().join("whisper-cli.exe");
        std::fs::write(&cli, b"").unwrap();
        let picked = super::find_model(Some(&cli)).unwrap();
        assert_eq!(picked.file_name().unwrap(), "ggml-tiny.en-q5_1.bin");
    }

    #[test]
    fn unlisted_models_fall_back_to_size() {
        assert!(rank("models/ggml-medium.bin", 500) < rank("models/ggml-large.bin", 900));
        assert!(rank("models/ggml-large.bin", 900) > rank("models/ggml-tiny.bin", 9_000_000));
    }
}
