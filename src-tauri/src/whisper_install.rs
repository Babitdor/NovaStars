//! First-run voice setup: fetch the whisper.cpp CLI and one ggml model into the app's data folder
//! so push-to-talk works on a machine with nothing installed.
//!
//! whisper.cpp ships its Windows binaries on rolling `b####` build tags, not on the `v1.9.x`
//! release tags (those carry no assets at all), so a version bump means re-pinning `CLI_URL`.

use crate::llm::Settings;
use serde_json::json;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter};

/// `whisper-bin-x64.zip` from build b5907 (9.2 MB): `whisper-cli.exe` plus the ggml/whisper DLLs
/// it loads. Taken from the release's asset list, not guessed.
///
/// shortcut: x64 only, Windows on ARM runs it under emulation. Swap for
/// `whisper-bin-win-cpu-arm64.zip` if that ever shows up in transcription time.
const CLI_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
/// `ggml-tiny.en.bin`, 77 704 715 bytes (74 MiB): the file the README already tells people to
/// download, and the smallest entry in `voice::PREFERRED`.
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin";
const MODEL_NAME: &str = "ggml-tiny.en.bin";
const CLI_NAME: &str = "whisper-cli.exe";
/// The push-to-talk progress event the panel listens on. Kokoro's download uses its own name so
/// the two installers never overwrite each other's progress line.
pub(crate) const EVENT: &str = "nova-whisper";

/// `<app data>/whisper`, next to `settings.json` so the download is findable and deletable.
fn home(app: &AppHandle) -> Result<PathBuf, String> {
    crate::data_dir(app).map(|dir| dir.join("whisper"))
}

/// Fetches whatever is missing, saves both paths and returns the settings for Setup to show.
/// Idempotent: an existing model or CLI is left alone, so a second click costs nothing. Emits
/// `nova-whisper` with `{ step, done, total }` while it downloads.
#[tauri::command]
pub async fn download_whisper(app: AppHandle) -> Result<Settings, String> {
    let folder = home(&app)?;
    let worker = app.clone();
    let target = folder.clone();
    tauri::async_runtime::spawn_blocking(move || install(&worker, &target))
        .await
        .map_err(|e| e.to_string())??;
    let model = folder.join("models").join(MODEL_NAME);
    let cli = folder.join("bin").join(CLI_NAME);
    let path = crate::settings_path(&app)?;
    let mut settings: Settings = crate::read_or_default(path.clone());
    settings.whisper_model = model.to_string_lossy().into_owned();
    settings.whisper_cli = cli.to_string_lossy().into_owned();
    crate::write_atomic(path, &settings)?;
    // Configure now instead of at the next Save: the hooks only install once a model is set, so
    // without this the first Ctrl+Alt+V after a download would do nothing.
    #[cfg(windows)]
    crate::desktop::configure_voice(&settings.clone().with_env());
    Ok(settings)
}

fn install(app: &AppHandle, home: &Path) -> Result<(), String> {
    let bin = home.join("bin");
    let models = home.join("models");
    for dir in [&bin, &models] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    let model = models.join(MODEL_NAME);
    if !model.is_file() {
        fetch(app, MODEL_URL, &model, "model", EVENT, None)?;
    }
    if !bin.join(CLI_NAME).is_file() {
        let archive = home.join("whisper-cpp.zip");
        fetch(app, CLI_URL, &archive, "cli", EVENT, None)?;
        let unpacked = extract(&archive, &bin);
        let _ = std::fs::remove_file(&archive);
        unpacked?;
    }
    Ok(())
}

/// What a download must hash and weigh before it is allowed to exist. Whisper's zip has no
/// published digest to pin, so it passes `None` and trusts the extract step to fail loudly.
pub(crate) struct Checksum {
    pub sha256: &'static str,
    pub size: u64,
}

/// Streams one file into `target`, writing to `.part` first so an interrupted download can never
/// leave a half model behind that looks installed. Progress goes to `event` as
/// `{ step, done, total }`, throttled to one emit per 150 ms. A `checksum`, when given, is
/// verified against the finished `.part` before the rename, so a corrupt download never lands
/// under the real name.
pub(crate) fn fetch(
    app: &AppHandle,
    url: &str,
    target: &Path,
    step: &str,
    event: &str,
    checksum: Option<&Checksum>,
) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("NovaStars")
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{url} answered HTTP {}.", response.status()));
    }
    let total = response.content_length().unwrap_or(0);
    let partial = target.with_extension("part");
    let mut file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut tick = std::time::Instant::now();
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|e| format!("Download failed: {e}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|e| format!("Couldn't save the download: {e}"))?;
        done += read as u64;
        if tick.elapsed().as_millis() >= 150 {
            tick = std::time::Instant::now();
            let _ = app.emit(event, json!({ "step": step, "done": done, "total": total }));
        }
    }
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if let Some(check) = checksum {
        if let Err(error) = verify(&partial, check) {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
    }
    std::fs::rename(&partial, target).map_err(|e| e.to_string())?;
    let _ = app.emit(event, json!({ "step": step, "done": done, "total": total.max(done) }));
    Ok(())
}

/// The `.part` file has to weigh exactly what the release published and hash to the digest it
/// published, otherwise it is a truncated or tampered download.
fn verify(partial: &Path, check: &Checksum) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let file = std::fs::File::open(partial)
        .map_err(|e| format!("Couldn't re-read the download to check it: {e}"))?;
    let mut hasher = Sha256::new();
    let len = std::io::copy(&mut std::io::BufReader::new(file), &mut hasher)
        .map_err(|e| format!("Couldn't hash the download: {e}"))?;
    if len != check.size {
        return Err(format!(
            "the download weighed {len} bytes, but the release published {}",
            check.size
        ));
    }
    let digest = format!("{:x}", hasher.finalize());
    if digest != check.sha256 {
        return Err(
            "the download did not match the digest the release published. Try again.".to_string(),
        );
    }
    Ok(())
}

/// Unpacks only the CLI and its DLLs. The archive also carries servers, tests and other runtimes
/// (parakeet, SDL, llama), which are not Nova's to install; `enclosed_name` is what stops a
/// crafted entry from escaping the folder.
fn extract(archive: &Path, bin: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("That download was not a zip: {e}"))?;
    let mut found = false;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
        let Some(path) = entry.enclosed_name() else { continue };
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name != CLI_NAME && !name.ends_with(".dll") {
            continue;
        }
        let target = bin.join(name);
        let mut out = std::fs::File::create(&target)
            .map_err(|e| format!("Couldn't write {}: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("Couldn't unpack {name}: {e}"))?;
        found |= name == CLI_NAME;
    }
    if !found {
        return Err(format!("That whisper.cpp download had no {CLI_NAME}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{extract, verify, Checksum};
    use std::io::Write as _;
    use std::path::{Path, PathBuf};

    /// sha256 of exactly `hello`, so the verifier's acceptance path is checked against an
    /// independently known digest instead of the same code that produced it.
    const HELLO: Checksum = Checksum {
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        size: 5,
    };

    #[test]
    fn the_checksum_admits_the_published_bytes_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("part");
        std::fs::File::create(&file).unwrap().write_all(b"hello").unwrap();
        assert!(verify(&file, &HELLO).is_ok());

        std::fs::File::create(&file).unwrap().write_all(b"hellO").unwrap();
        let digest = verify(&file, &HELLO).unwrap_err();
        assert!(digest.contains("digest"), "{digest}");

        std::fs::File::create(&file).unwrap().write_all(b"hell").unwrap();
        let size = verify(&file, &HELLO).unwrap_err();
        assert!(size.contains("bytes"), "{size}");
    }

    /// A real archive with the edge cases the filter exists for: the CLI, one DLL, an exe that
    /// must be skipped, and an entry that tries to leave the folder.
    fn archive(dir: &Path) -> PathBuf {
        let path = dir.join("whisper-cpp.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for name in [
            "Release/whisper-cli.exe",
            "Release/whisper.dll",
            "Release/whisper-server.exe",
            "Release/bench.exe",
            "../escape.dll",
        ] {
            zip.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn unpacks_the_cli_and_dlls_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        extract(&archive(dir.path()), &bin).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&bin)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["whisper-cli.exe", "whisper.dll"]);
        assert!(!dir.path().join("escape.dll").exists());
    }
}
