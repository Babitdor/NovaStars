//! Sync between computers through a folder both can see (OneDrive, Dropbox, a network share).
//! Each PC writes only its own file, `NovaStars-sync-<device>.bin`, encrypted with the user's
//! passphrase (PBKDF2-SHA256 → AES-256-GCM), and merges everyone else's. Nothing is readable in
//! the shared folder without the passphrase.
//!
//! What travels: reminders (not scheduled jobs — those stay on one PC so a job never runs twice)
//! with their removals, and Nova's own skills. The Second Brain syncs itself if it lives in the
//! shared folder; conversation history never leaves the PC.

use std::path::Path;

use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::reminders::{self, Reminder};

const MAGIC: &[u8] = b"NOVASYNC1";
const ROUNDS: u32 = 150_000;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Payload {
    device: String,
    reminders: Vec<Reminder>,
    removed: Vec<String>,
    /// (slug, SKILL.md text, modified unix seconds)
    skills: Vec<(String, String, u64)>,
}

fn key(passphrase: &str, salt: &[u8]) -> LessSafeKey {
    let mut bytes = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(ROUNDS).unwrap(), salt, passphrase.as_bytes(), &mut bytes);
    LessSafeKey::new(UnboundKey::new(&aead::AES_256_GCM, &bytes).expect("a 32-byte key"))
}

pub fn encrypt(passphrase: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    let random = SystemRandom::new();
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    random.fill(&mut salt).map_err(|_| "No randomness available.")?;
    random.fill(&mut nonce).map_err(|_| "No randomness available.")?;
    let mut sealed = plain.to_vec();
    key(passphrase, &salt)
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(MAGIC), &mut sealed)
        .map_err(|_| "Couldn't encrypt the sync file.")?;
    Ok([MAGIC, &salt, &nonce, &sealed].concat())
}

pub fn decrypt(passphrase: &str, file: &[u8]) -> Result<Vec<u8>, String> {
    let body = file.strip_prefix(MAGIC).ok_or("Not a NovaStars sync file.")?;
    if body.len() < 28 + 16 {
        return Err("The sync file is cut short.".into());
    }
    let (salt, rest) = body.split_at(16);
    let (nonce, sealed) = rest.split_at(12);
    let mut buffer = sealed.to_vec();
    let plain = key(passphrase, salt)
        .open_in_place(Nonce::try_assume_unique_for_key(nonce).unwrap(), Aad::from(MAGIC), &mut buffer)
        .map_err(|_| "The passphrase doesn't match the other computer's.")?;
    Ok(plain.to_vec())
}

fn device_id(data_dir: &Path) -> Result<String, String> {
    let file = data_dir.join("device-id");
    if let Ok(id) = std::fs::read_to_string(&file) {
        if !id.trim().is_empty() {
            return Ok(id.trim().to_string());
        }
    }
    let mut bytes = [0u8; 6];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "No randomness available.")?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    std::fs::write(&file, &id).map_err(|e| e.to_string())?;
    Ok(id)
}

fn own_skills(data_dir: &Path) -> Vec<(String, String, u64)> {
    let Ok(entries) = std::fs::read_dir(crate::skills::own_dir(data_dir)) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.path().join("SKILL.md");
            let text = std::fs::read_to_string(&file).ok()?;
            let modified = std::fs::metadata(&file).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some((entry.file_name().to_string_lossy().to_string(), text, modified))
        })
        .collect()
}

/// One round: merge the other computers' files, then write ours. Returns a one-line summary.
pub fn run(data_dir: &Path, folder: &str, passphrase: &str) -> Result<String, String> {
    let folder = Path::new(folder.trim());
    if !folder.is_dir() {
        return Err(format!("The sync folder {} doesn't exist.", folder.display()));
    }
    if passphrase.chars().count() < 8 {
        return Err("Use a sync passphrase of 8 characters or more.".into());
    }
    let device = device_id(data_dir)?;
    let mine = format!("NovaStars-sync-{device}.bin");
    let mut others = Vec::new();
    let mut unreadable = 0;
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("NovaStars-sync-") || !name.ends_with(".bin") || name == mine {
            continue;
        }
        match std::fs::read(entry.path()).map_err(|e| e.to_string()).and_then(|bytes| decrypt(passphrase, &bytes)) {
            Ok(plain) => match serde_json::from_slice::<Payload>(&plain) {
                Ok(payload) => others.push(payload),
                Err(_) => unreadable += 1,
            },
            Err(_) => unreadable += 1,
        }
    }
    let (added, dropped) = reminders::with_store(data_dir, |store| {
        let (mut added, mut dropped) = (0, 0);
        for other in &others {
            for id in &other.removed {
                if store.reminders.iter().any(|r| &r.id == id) {
                    store.reminders.retain(|r| &r.id != id);
                    dropped += 1;
                }
                if !store.removed.contains(id) {
                    store.removed.push(id.clone());
                }
            }
            for reminder in other.reminders.iter().filter(|r| !r.job) {
                if !store.reminders.iter().any(|r| r.id == reminder.id) && !store.removed.contains(&reminder.id) {
                    store.reminders.push(reminder.clone());
                    added += 1;
                }
            }
        }
        Ok((added, dropped))
    })?;
    let local_skills = own_skills(data_dir);
    let mut skills_in = 0;
    for other in &others {
        for (slug, text, modified) in &other.skills {
            let clean = crate::skills::slug_of(slug);
            if clean.is_empty() || text.len() > 60_000 {
                continue;
            }
            let newer = local_skills.iter().find(|(s, _, _)| s == &clean).is_none_or(|(_, _, mine)| modified > mine);
            if newer {
                let dir = crate::skills::own_dir(data_dir).join(&clean);
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                std::fs::write(dir.join("SKILL.md"), text).map_err(|e| e.to_string())?;
                skills_in += 1;
            }
        }
    }
    let store = reminders::with_store(data_dir, |store| Ok(store.clone()))?;
    let payload = Payload {
        device,
        reminders: store.reminders.into_iter().filter(|r| !r.job).collect(),
        removed: store.removed,
        skills: own_skills(data_dir),
    };
    let sealed = encrypt(passphrase, &serde_json::to_vec(&payload).map_err(|e| e.to_string())?)?;
    let tmp = folder.join(format!("{mine}.tmp"));
    std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, folder.join(&mine)).map_err(|e| e.to_string())?;
    let mut summary = format!("Synced with {} other computer(s): {added} reminder(s) in, {dropped} removed, {skills_in} skill(s) in.", others.len());
    if unreadable > 0 {
        summary.push_str(&format!(" {unreadable} file(s) used a different passphrase."));
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_files_open_only_with_the_passphrase() {
        let sealed = encrypt("correct horse", b"hello").unwrap();
        assert!(!sealed.windows(5).any(|w| w == b"hello"));
        assert_eq!(decrypt("correct horse", &sealed).unwrap(), b"hello");
        assert!(decrypt("wrong horse!", &sealed).is_err());
    }

    #[test]
    fn two_computers_share_reminders_and_removals_but_not_jobs() {
        let shared = tempfile::tempdir().unwrap();
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = shared.path().to_str().unwrap();
        let note = reminders::add(a.path(), "water the plants", "in 2 hours", "", false).unwrap();
        reminders::add(a.path(), "news summary", "in 3 hours", "daily", true).unwrap();
        crate::skills::save(a.path(), "Weekly review", "Sum up", "1. Read").unwrap();
        run(a.path(), folder, "a long passphrase").unwrap();
        run(b.path(), folder, "a long passphrase").unwrap();
        let on_b = reminders::list(b.path());
        assert_eq!(on_b.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["water the plants"]);
        assert_eq!(crate::skills::list(b.path(), None).len(), 1);
        // Removing it on B removes it on A after both sync.
        reminders::remove(b.path(), &note.id).unwrap();
        run(b.path(), folder, "a long passphrase").unwrap();
        run(a.path(), folder, "a long passphrase").unwrap();
        assert!(reminders::list(a.path()).iter().all(|r| r.id != note.id));
        assert!(run(b.path(), folder, "short").is_err());
    }
}
