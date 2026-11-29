//! Shared model downloads: one streaming fetch used by every first-run installer.
//!
//! Files land under `.part` and are verified against the size and SHA-256 the model host
//! publishes before the rename, so an interrupted or tampered download never looks installed.
//! Progress goes out as a Tauri event named by the caller, throttled to one emit per 150 ms.

use serde_json::json;
use std::io::{Read, Write};
use std::path::Path;
use tauri::{AppHandle, Emitter};

/// What a download must hash and weigh before it is allowed to exist.
pub(crate) struct Checksum {
    pub sha256: &'static str,
    pub size: u64,
}

/// Streams one file into `target`, writing to `.part` first. `event` receives
/// `{ step, done, total }` while it runs. A `checksum`, when given, is verified against the
/// finished `.part` before the rename.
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
    let _ = app.emit(
        event,
        json!({ "step": step, "done": done, "total": total.max(done) }),
    );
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

#[cfg(test)]
mod tests {
    use super::{verify, Checksum};
    use std::io::Write as _;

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
        std::fs::File::create(&file)
            .unwrap()
            .write_all(b"hello")
            .unwrap();
        assert!(verify(&file, &HELLO).is_ok());

        std::fs::File::create(&file)
            .unwrap()
            .write_all(b"hellO")
            .unwrap();
        let digest = verify(&file, &HELLO).unwrap_err();
        assert!(digest.contains("digest"), "{digest}");

        std::fs::File::create(&file)
            .unwrap()
            .write_all(b"hell")
            .unwrap();
        let size = verify(&file, &HELLO).unwrap_err();
        assert!(size.contains("bytes"), "{size}");
    }
}
