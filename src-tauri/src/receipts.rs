//! Receipts: a timeline of everything the agent did — what it looked at, what it changed, what
//! it clicked — with undo where undo is honest. Computer use earns trust by being inspectable.
//!
//! Tools that can be reversed hand an `Undo` to `offer` while they run (same thread as the agent
//! loop); the loop then records the call with `record`, which takes that offer. Screen actions
//! can't be reversed reliably, so their receipts say so instead of pretending.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

const KEEP: usize = 300;
/// Thumbnails are kept for the newest receipts only, so the file stays small.
const KEEP_THUMBS: usize = 30;
const THUMB_WIDTH: u32 = 240;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Undo {
    /// Put a file back as it was (`previous: None` means it didn't exist: remove it).
    RestoreFile { path: PathBuf, previous: Option<String> },
    CancelReminder { id: String },
    DeleteTask { id: u64 },
    DeleteSkill { slug: String },
    ForgetMemory { id: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: u64,
    /// Unix seconds.
    pub at: i64,
    pub tool: String,
    pub summary: String,
    pub result: String,
    /// What the screen looked like right after (PNG, base64, small), for screen tools.
    #[serde(default)]
    pub thumb: Option<String>,
    #[serde(default)]
    pub undo: Option<Undo>,
    #[serde(default)]
    pub undone: bool,
    /// Done by a background agent rather than the user's own request.
    #[serde(default)]
    pub background: bool,
}

thread_local! {
    static OFFER: RefCell<Option<Undo>> = const { RefCell::new(None) };
}

/// Called by a tool that just did something reversible.
pub fn offer(undo: Undo) {
    OFFER.with(|offer| *offer.borrow_mut() = Some(undo));
}

fn take_offer() -> Option<Undo> {
    OFFER.with(|offer| offer.borrow_mut().take())
}

/// Reads that leave no trace (listing tasks, reading notes) aren't receipts; everything that
/// looked at the screen, touched the web, or changed something is.
pub fn worth_a_receipt(tool: &str) -> bool {
    !matches!(tool, "list_tasks" | "list_reminders" | "recall_memory" | "use_skill" | "read_file" | "list_files" | "search_files")
}

static LOCK: Mutex<()> = Mutex::new(());

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("receipts.json")
}

pub fn load(data_dir: &Path) -> Vec<Receipt> {
    std::fs::read_to_string(path(data_dir)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn save(data_dir: &Path, receipts: &[Receipt]) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let tmp = path(data_dir).with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(receipts).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path(data_dir)).map_err(|e| e.to_string())
}

/// A small PNG of a screenshot, for the timeline.
pub fn thumbnail(png_base64: &str) -> Option<String> {
    use image::ImageEncoder;
    let bytes = base64::engine::general_purpose::STANDARD.decode(png_base64).ok()?;
    let picture = image::load_from_memory(&bytes).ok()?;
    let height = (picture.height() as u64 * THUMB_WIDTH as u64 / picture.width().max(1) as u64).max(1) as u32;
    let small = picture.thumbnail(THUMB_WIDTH, height).to_rgb8();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(small.as_raw(), small.width(), small.height(), image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(out))
}

/// Appends one receipt (newest last), keeping the file bounded.
pub fn append(data_dir: &Path, mut receipt: Receipt) -> Result<Receipt, String> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = load(data_dir);
    receipt.id = all.last().map_or(1, |last| last.id + 1);
    all.push(receipt.clone());
    let excess = all.len().saturating_sub(KEEP);
    all.drain(..excess);
    let keep_from = all.len().saturating_sub(KEEP_THUMBS);
    for old in &mut all[..keep_from] {
        old.thumb = None;
    }
    save(data_dir, &all)?;
    Ok(receipt)
}

/// The agent loop's hook: one receipt per tool call worth recording.
pub fn record(app: Option<&AppHandle>, tool: &str, summary: &str, result: &str, image: Option<&str>, background: bool) {
    let undo = take_offer();
    let Some(app) = app else { return };
    if !worth_a_receipt(tool) {
        return;
    }
    let Ok(data) = app.path().app_data_dir() else { return };
    let receipt = Receipt {
        id: 0,
        at: chrono::Local::now().timestamp(),
        tool: tool.to_string(),
        summary: summary.chars().take(200).collect(),
        result: result.chars().take(400).collect(),
        thumb: image.and_then(thumbnail),
        undo,
        undone: false,
        background,
    };
    if let Ok(saved) = append(&data, receipt) {
        let _ = app.emit("nova-receipt", &saved);
    }
}

/// Reverses one receipt's change. What it can't reverse, it says.
pub fn undo(app: &AppHandle, id: u64) -> Result<String, String> {
    let data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let receipt = {
        let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        load(&data).into_iter().find(|r| r.id == id).ok_or("That receipt is gone.")?
    };
    if receipt.undone {
        return Err("Already undone.".into());
    }
    let what = receipt.undo.clone().ok_or("This one can't be undone automatically.")?;
    let said = match what {
        Undo::RestoreFile { path, previous } => match previous {
            Some(text) => std::fs::write(&path, text).map(|_| format!("Put {} back as it was.", path.display())),
            None => std::fs::remove_file(&path).map(|_| format!("Removed {}, which Nova had created.", path.display())),
        }
        .map_err(|e| e.to_string())?,
        Undo::CancelReminder { id } => crate::reminders::remove(&data, &id).map(|r| format!("Removed the reminder \"{}\".", r.text))?,
        Undo::DeleteTask { id } => crate::update_board(app, |board| Ok(board.delete(id))).map(|_| "Removed the task.".to_string())?,
        Undo::DeleteSkill { slug } => crate::skills::delete(&data, &slug).map(|_| format!("Removed the skill {slug}."))?,
        Undo::ForgetMemory { id } => {
            let brain = crate::brain::resolve(&crate::current_settings(app).second_brain)?.ok_or("The Second Brain is not set.")?;
            crate::memory::forget(&brain, &id).map(|_| "Forgot that memory.".to_string())?
        }
    };
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = load(&data);
    if let Some(receipt) = all.iter_mut().find(|r| r.id == id) {
        receipt.undone = true;
    }
    save(&data, &all)?;
    let _ = app.emit("nova-receipts-changed", ());
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(tool: &str) -> Receipt {
        Receipt { id: 0, at: 0, tool: tool.into(), summary: String::new(), result: String::new(), thumb: Some("x".into()), undo: None, undone: false, background: false }
    }

    #[test]
    fn receipts_are_numbered_bounded_and_keep_thumbnails_only_for_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..(KEEP + 5) {
            append(dir.path(), receipt("computer")).unwrap();
        }
        let all = load(dir.path());
        assert_eq!(all.len(), KEEP);
        assert_eq!(all.last().unwrap().id, (KEEP + 5) as u64);
        assert_eq!(all.iter().filter(|r| r.thumb.is_some()).count(), KEEP_THUMBS);
    }

    #[test]
    fn an_offer_rides_with_exactly_the_next_receipt() {
        offer(Undo::DeleteTask { id: 7 });
        assert_eq!(take_offer(), Some(Undo::DeleteTask { id: 7 }));
        assert_eq!(take_offer(), None);
        assert!(!worth_a_receipt("read_file") && worth_a_receipt("computer") && worth_a_receipt("screenshot"));
    }

    #[test]
    fn a_thumbnail_is_a_small_png() {
        use image::ImageEncoder;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(&vec![200u8; 960 * 540 * 3], 960, 540, image::ExtendedColorType::Rgb8).unwrap();
        let thumb = thumbnail(&base64::engine::general_purpose::STANDARD.encode(png)).unwrap();
        let decoded = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(thumb).unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (240, 135));
    }
}
