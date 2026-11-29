use base64::Engine;
use std::process::Command;

#[tauri::command]
pub async fn transcribe_voice(app: tauri::AppHandle, wav: String) -> Result<String, String> {
    if wav.len() > 1_300_000 {
        return Err("Voice recordings are limited to 30 seconds.".into());
    }
    let settings = crate::current_settings(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let model = settings.whisper_model.trim();
        if !std::path::Path::new(model).is_file() {
            return Err("Choose an installed whisper.cpp model file in Setup.".into());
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
