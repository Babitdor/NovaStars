//! Focus mode: a timed block of work. While it runs, the scheduler glances at the window in front
//! and Nova nudges when it stays on a distraction. In memory only: a restart ends the block.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

/// Two looks in a row on a distraction before a nudge: a quick glance is fine.
const DRIFT_CHECKS: u32 = 2;
const NUDGE_GAP: Duration = Duration::from_secs(3 * 60);
const MIN_MINUTES: u64 = 5;
const MAX_MINUTES: u64 = 240;

pub const DEFAULT_DISTRACTIONS: &str = "YouTube, Reddit, Twitter, X.com, TikTok, Instagram, Facebook, Netflix, Twitch, Steam, Epic Games, Roblox, Minecraft, Discord";

struct Block {
    until: Instant,
    minutes: u64,
    task: String,
    streak: u32,
    nudged: Option<Instant>,
    on: Option<String>,
}

static BLOCK: Mutex<Option<Block>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub active: bool,
    pub task: String,
    pub minutes: u64,
    pub left_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    Nudge { text: String },
    End { text: String },
}

pub fn start(minutes: u64, task: &str) -> Status {
    let minutes = minutes.clamp(MIN_MINUTES, MAX_MINUTES);
    *BLOCK.lock().unwrap() = Some(Block {
        until: Instant::now() + Duration::from_secs(minutes * 60),
        minutes,
        task: task.trim().chars().take(120).collect(),
        streak: 0,
        nudged: None,
        on: None,
    });
    status()
}

pub fn stop() -> bool {
    BLOCK.lock().unwrap().take().is_some()
}

pub fn status() -> Status {
    match &*BLOCK.lock().unwrap() {
        Some(block) => Status {
            active: true,
            task: block.task.clone(),
            minutes: block.minutes,
            left_secs: block.until.saturating_duration_since(Instant::now()).as_secs(),
        },
        None => Status { active: false, task: String::new(), minutes: 0, left_secs: 0 },
    }
}

/// The list entry the front window matches, by program name or a whole word of its title.
/// Nova itself never counts.
pub fn distraction(app: &str, title: &str, list: &str) -> Option<String> {
    let app = app.to_lowercase();
    if app.is_empty() || app.starts_with("nova") {
        return None;
    }
    let title = title.to_lowercase();
    let list = if list.trim().is_empty() { DEFAULT_DISTRACTIONS } else { list };
    list.split([',', ';', '\n'])
        .map(str::trim)
        .filter(|entry| entry.len() >= 2)
        .find(|entry| {
            let needle = entry.to_lowercase();
            let needle = needle.trim_start_matches("www.");
            app.contains(needle) || whole_word(&title, needle)
        })
        .map(str::to_string)
}

fn whole_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(at, _)| {
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// One look at the front window. `None` when there is nothing to say.
pub fn tick(app: &str, title: &str, list: &str) -> Option<Event> {
    let mut guard = BLOCK.lock().unwrap();
    let block = guard.as_mut()?;
    let now = Instant::now();
    if now >= block.until {
        let text = if block.task.is_empty() {
            format!("Focus block done: {} minutes. Nice work — take a short break.", block.minutes)
        } else {
            format!("Focus block done: {} minutes on {}. Nice work — take a short break.", block.minutes, block.task)
        };
        *guard = None;
        return Some(Event::End { text });
    }
    let Some(hit) = distraction(app, title, list) else {
        block.streak = 0;
        block.on = None;
        return None;
    };
    block.streak = if block.on.as_deref() == Some(hit.as_str()) { block.streak + 1 } else { 1 };
    block.on = Some(hit.clone());
    if block.streak < DRIFT_CHECKS || block.nudged.is_some_and(|at| now - at < NUDGE_GAP) {
        return None;
    }
    block.nudged = Some(now);
    let left = block.until.saturating_duration_since(now).as_secs().div_ceil(60);
    let task = if block.task.is_empty() { "your focus block".to_string() } else { block.task.clone() };
    Some(Event::Nudge { text: format!("{hit} can wait — {left} min left on {task}.") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distractions_match_by_program_or_whole_title_word() {
        assert_eq!(distraction("chrome.exe", "Funny cats - YouTube - Google Chrome", ""), Some("YouTube".into()));
        assert_eq!(distraction("steam.exe", "", ""), Some("Steam".into()));
        assert_eq!(distraction("code.exe", "youtube-dl notes.md", "chess.com"), None);
        assert_eq!(distraction("chrome.exe", "Play - chess.com", "chess.com, lichess"), Some("chess.com".into()));
        assert_eq!(distraction("code.exe", "steamroller.rs - VS Code", ""), None, "a word inside another word is not a hit");
        assert_eq!(distraction("NovaStars.exe", "YouTube", ""), None);
    }

    #[test]
    fn a_block_nudges_after_two_looks_and_then_waits() {
        start(25, "the report");
        assert_eq!(tick("chrome.exe", "Reddit", ""), None);
        assert!(matches!(tick("chrome.exe", "Reddit", ""), Some(Event::Nudge { .. })));
        assert_eq!(tick("chrome.exe", "Reddit", ""), None, "one nudge per gap");
        assert_eq!(tick("code.exe", "report.md", ""), None);
        assert!(stop());
        assert!(!status().active);
    }
}
