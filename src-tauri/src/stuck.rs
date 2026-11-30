//! Notice when the user is stuck — once. An error dialog comes up, or the same window has held
//! their attention for a long stretch: Nova offers help one time and then stays quiet about it.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use serde::Serialize;

/// The same window this long, while active, counts as "a long time on one thing".
const LONG_STRETCH: Duration = Duration::from_secs(45 * 60);
/// However stuck things look, never more than one offer per this long.
const QUIET: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Offer {
    pub title: String,
    pub text: String,
    /// What to ask the companion if the user says yes.
    pub ask: String,
}

#[derive(Default)]
pub struct Tracker {
    offered: HashSet<u64>,
    last_offer: Option<Instant>,
    focus: Option<(String, Instant)>,
}

fn key(parts: &[&str]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// Words that make a dialog an error rather than a question.
pub fn error_like(text: &str) -> bool {
    let text = text.to_lowercase();
    ["error", "failed", "failure", "exception", "cannot", "can't", "couldn't", "could not", "unable", "denied",
        "not found", "invalid", "crash", "stopped working", "not responding", "problem", "fatal"]
        .iter()
        .any(|word| text.contains(word))
}

impl Tracker {
    /// One look at the window in front. `dialog` is true for a standard dialog box; `text` is its
    /// message. `active` is whether the user has touched the PC recently.
    pub fn observe(&mut self, app: &str, title: &str, dialog: bool, text: &str, active: bool, now: Instant) -> Option<Offer> {
        if app.to_lowercase().starts_with("nova") || app.is_empty() {
            return None;
        }
        let quiet = self.last_offer.is_some_and(|at| now.duration_since(at) < QUIET);
        if dialog && error_like(&format!("{title} {text}")) {
            let id = key(&["error", app, title, text]);
            if quiet || !self.offered.insert(id) {
                return None;
            }
            self.last_offer = Some(now);
            let message: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            let app_name = app.trim_end_matches(".exe");
            return Some(Offer {
                title: "That looks like an error".into(),
                text: format!("{app_name} says: \"{}\". Want me to explain it and how to fix it?", if message.is_empty() { title } else { &message }),
                ask: format!("An error dialog just came up in {app_name}, titled \"{title}\", saying: \"{message}\". Explain in plain words what it means and the most likely fix. Take a screenshot if you need to see it."),
            });
        }
        let here = format!("{app}\u{1f}{title}");
        match &self.focus {
            Some((same, since)) if *same == here => {
                if active && now.duration_since(*since) >= LONG_STRETCH && !quiet && self.offered.insert(key(&["stretch", &here])) {
                    self.last_offer = Some(now);
                    let app_name = app.trim_end_matches(".exe");
                    return Some(Offer {
                        title: "A while on this one".into(),
                        text: format!("You've been on {app_name} for a good while. Want a hand with it — or is it time for a short break?"),
                        ask: format!("I've been working in {app_name} (\"{title}\") for a long time and might be stuck. Take a screenshot, see what I'm doing, and suggest one concrete next step."),
                    });
                }
            }
            _ => self.focus = Some((here, now)),
        }
        None
    }
}

/// The scheduler's look: the window in front, whether it's a dialog, and its message text.
#[cfg(windows)]
pub fn tick(tracker: &mut Tracker) -> Option<Offer> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, GetForegroundWindow, GetWindowTextW};
    let (app, title) = crate::desktop::foreground();
    let window = unsafe { GetForegroundWindow() };
    let class = |hwnd: HWND| {
        let mut name = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
        String::from_utf16_lossy(&name[..n])
    };
    let dialog = !window.is_invalid() && class(window) == "#32770";
    let mut text = String::new();
    if dialog {
        unsafe extern "system" fn collect(child: HWND, out: LPARAM) -> BOOL {
            let text = unsafe { &mut *(out.0 as *mut String) };
            let mut name = [0u16; 32];
            let n = unsafe { GetClassNameW(child, &mut name) }.max(0) as usize;
            if String::from_utf16_lossy(&name[..n]) == "Static" {
                let mut buffer = [0u16; 512];
                let len = unsafe { GetWindowTextW(child, &mut buffer) }.max(0) as usize;
                let piece = String::from_utf16_lossy(&buffer[..len]);
                if !piece.trim().is_empty() && text.len() < 1000 {
                    text.push_str(piece.trim());
                    text.push(' ');
                }
            }
            BOOL(1)
        }
        unsafe { let _ = EnumChildWindows(Some(window), Some(collect), LPARAM(&mut text as *mut String as isize)); }
    }
    let active = crate::day::idle_seconds() < 120;
    tracker.observe(&app, &title, dialog, text.trim(), active, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_dialog_gets_one_offer_and_then_quiet() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        let offer = tracker.observe("excel.exe", "Microsoft Excel", true, "Cannot open the file because it is locked.", true, now).unwrap();
        assert!(offer.text.contains("excel says") && offer.ask.contains("locked"));
        assert!(tracker.observe("excel.exe", "Microsoft Excel", true, "Cannot open the file because it is locked.", true, now + Duration::from_secs(60 * 60)).is_none(), "the same error never twice");
        assert!(tracker.observe("word.exe", "Word", true, "Access denied.", true, now + Duration::from_secs(60)).is_none(), "quiet for a while after any offer");
        assert!(tracker.observe("word.exe", "Save As", true, "Do you want to replace it?", true, now + Duration::from_secs(3600)).is_none(), "a question isn't an error");
    }

    #[test]
    fn a_long_stretch_on_one_window_is_noticed_once_and_never_for_nova() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        assert!(tracker.observe("code.exe", "main.rs", false, "", true, start).is_none());
        assert!(tracker.observe("code.exe", "main.rs", false, "", true, start + Duration::from_secs(30 * 60)).is_none());
        assert!(tracker.observe("code.exe", "main.rs", false, "", false, start + LONG_STRETCH).is_none(), "away from the PC doesn't count");
        assert!(tracker.observe("code.exe", "main.rs", false, "", true, start + LONG_STRETCH).is_some());
        assert!(tracker.observe("code.exe", "main.rs", false, "", true, start + LONG_STRETCH * 3).is_none(), "once per window");
        assert!(tracker.observe("NovaStars.exe", "Nova", true, "error", true, start + LONG_STRETCH * 4).is_none());
    }
}
