//! Cards: small windows Nova opens to explain or track something — a checklist you can tick, a
//! mind map, a chart, a quiz, a table, a note, a 3D model. Rust keeps each card's data, so the
//! agent can see what the user ticked or added; the card window only renders and edits it.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

pub const KINDS: [&str; 7] = ["checklist", "mindmap", "chart", "quiz", "table", "note", "model3d"];
const MAX_OPEN: usize = 8;
const MAX_DATA: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub data: Value,
}

static CARDS: Mutex<Vec<Card>> = Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The shape each kind needs, checked before a window opens so a malformed card fails as a
/// tool result the model can fix, not as a blank window.
pub fn validate(kind: &str, data: &Value) -> Result<(), String> {
    let list = |key: &str| data.get(key).and_then(Value::as_array).filter(|a| !a.is_empty());
    let ok = match kind {
        "checklist" => list("items").is_some(),
        "mindmap" => data.get("root").and_then(Value::as_str).is_some() && list("branches").is_some(),
        "chart" => list("labels").is_some() && list("series").is_some(),
        "quiz" => list("questions").is_some(),
        "table" => list("columns").is_some() && data.get("rows").and_then(Value::as_array).is_some(),
        "note" => data.get("markdown").and_then(Value::as_str).is_some(),
        "model3d" => list("parts").is_some(),
        _ => return Err(format!("Card kind must be one of {}.", KINDS.join(", "))),
    };
    if !ok {
        return Err(format!("A {kind} card is missing its data; see the data description for {kind}."));
    }
    if data.to_string().len() > MAX_DATA {
        return Err("Keep a card's data under 64 KB.".into());
    }
    Ok(())
}

pub fn show(app: &AppHandle, kind: &str, title: &str, data: Value) -> Result<String, String> {
    validate(kind, &data)?;
    let id = format!("c{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let card = Card { id: id.clone(), kind: kind.into(), title: title.trim().chars().take(80).collect(), data };
    {
        let mut cards = CARDS.lock().unwrap();
        if cards.len() >= MAX_OPEN {
            let oldest = cards.remove(0);
            if let Some(window) = app.get_webview_window(&format!("card-{}", oldest.id)) {
                let _ = window.close();
            }
        }
        cards.push(card.clone());
    }
    let (width, height) = match kind {
        "mindmap" | "model3d" | "chart" => (560.0, 440.0),
        "table" => (520.0, 360.0),
        _ => (400.0, 420.0),
    };
    let window = tauri::WebviewWindowBuilder::new(app, format!("card-{id}"), tauri::WebviewUrl::default())
        .title(if card.title.is_empty() { "Nova card" } else { &card.title })
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(false)
        .resizable(true)
        .inner_size(width, height)
        .min_inner_size(260.0, 200.0)
        .focused(false)
        .build()
        .map_err(|e| format!("Couldn't open the card: {e}"))?;
    // Stagger new cards so they don't stack exactly on top of each other.
    let offset = (NEXT.load(std::sync::atomic::Ordering::Relaxed) % 6) as i32 * 28;
    if let Ok(Some(monitor)) = window.current_monitor() {
        let area = monitor.work_area();
        let _ = window.set_position(tauri::PhysicalPosition::new(
            area.position.x + area.size.width as i32 - (width * monitor.scale_factor()) as i32 - 40 - offset,
            area.position.y + 60 + offset,
        ));
    }
    Ok(id)
}

pub fn get(id: &str) -> Option<Card> {
    CARDS.lock().unwrap().iter().find(|c| c.id == id).cloned()
}

/// The card window saved an edit (a tick, a new item, a quiz answer).
pub fn update(app: &AppHandle, id: &str, data: Value) -> Result<(), String> {
    let mut cards = CARDS.lock().unwrap();
    let card = cards.iter_mut().find(|c| c.id == id).ok_or("That card is closed.")?;
    validate(&card.kind, &data)?;
    card.data = data;
    let _ = app.emit("nova-card-changed", card.id.clone());
    Ok(())
}

pub fn close(app: &AppHandle, id: &str) {
    CARDS.lock().unwrap().retain(|c| c.id != id);
    if let Some(window) = app.get_webview_window(&format!("card-{id}")) {
        let _ = window.close();
    }
}

/// What the agent is told about open cards: checklists in full (so it sees ticks and edits),
/// the rest by title.
pub fn prompt_block() -> String {
    let cards = CARDS.lock().unwrap();
    if cards.is_empty() {
        return String::new();
    }
    let mut block = String::from("\n\nCards open on screen (edits are the user's):");
    for card in cards.iter() {
        block.push_str(&format!("\n- {} {} \"{}\"", card.id, card.kind, card.title));
        if card.kind == "checklist" {
            for item in card.data["items"].as_array().into_iter().flatten().take(30) {
                let done = item["done"].as_bool().unwrap_or(false);
                let text = item["text"].as_str().or(item.as_str()).unwrap_or_default();
                block.push_str(&format!("\n  [{}] {}", if done { "x" } else { " " }, text.chars().take(100).collect::<String>()));
            }
        }
        if card.kind == "quiz" {
            if let Some(score) = card.data.get("score") {
                block.push_str(&format!(" (score {score})"));
            }
        }
    }
    block
}

/// Saves what the card window shows as a PNG in Downloads. The card is captured from the screen,
/// so it saves exactly what you see.
#[cfg(windows)]
pub fn save_image(app: &AppHandle, id: &str) -> Result<String, String> {
    use base64::Engine;
    let window = app.get_webview_window(&format!("card-{id}")).ok_or("That card is closed.")?;
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let region = windows::Win32::Foundation::RECT {
        left: position.x,
        top: position.y,
        right: position.x + size.width as i32,
        bottom: position.y + size.height as i32,
    };
    let frame = crate::screen::Frame::capture(region, (size.width.max(size.height)) as i32)?;
    let image = frame.image()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(image.data).map_err(|e| e.to_string())?;
    let title = get(id).map(|c| c.title).unwrap_or_default();
    let name: String = title.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-').collect::<String>().trim().to_string();
    let dir = app.path().download_dir().map_err(|e| e.to_string())?;
    let file = dir.join(format!("{} {}.png", if name.is_empty() { "Nova card" } else { &name }, chrono::Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    Ok(file.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_kind_checks_its_shape() {
        assert!(validate("checklist", &json!({ "items": [{ "text": "a", "done": false }] })).is_ok());
        assert!(validate("checklist", &json!({ "items": [] })).is_err());
        assert!(validate("mindmap", &json!({ "root": "Rust", "branches": [{ "label": "Ownership" }] })).is_ok());
        assert!(validate("chart", &json!({ "labels": ["a"], "series": [{ "name": "x", "values": [1] }] })).is_ok());
        assert!(validate("table", &json!({ "columns": ["a"], "rows": [] })).is_ok());
        assert!(validate("note", &json!({ "markdown": "# hi" })).is_ok());
        assert!(validate("model3d", &json!({ "parts": [{ "shape": "box" }] })).is_ok());
        assert!(validate("poster", &json!({})).unwrap_err().contains("one of"));
        let huge = json!({ "markdown": "x".repeat(70_000) });
        assert!(validate("note", &huge).is_err());
    }
}
