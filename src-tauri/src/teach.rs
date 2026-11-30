//! Teach by showing: "watch me do this once". While recording, low-level hooks note each click
//! (and, resolved a moment later through UI Automation, the name of what was clicked) and each
//! key. Stopping turns the recording into a skill Nova can repeat with the computer tool.
//!
//! Privacy: recording only ever starts on an explicit request, shows a badge the whole time,
//! never keeps text typed into a password field, ignores Nova's own windows and shortcuts, and
//! stops by itself after `MAX_RECORDING`. The raw recording is never written to disk — only the
//! skill made from it, which the user can read and delete like any other.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

const MAX_EVENTS: usize = 2000;
pub const MAX_RECORDING: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Click { name: String, role: String, app: String, x: u32, y: u32, right: bool, password: bool, at_ms: u64, nova: bool },
    /// A printable character, already mapped through the user's keyboard layout.
    Char(char),
    /// Enter, Tab, Backspace, arrows… or a chord with Ctrl / Alt / Win.
    Key(String),
}

/// One recorded step, ready to read (and to hand the model).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Step {
    Click { target: String, app: String, right: bool, double: bool, x: u32, y: u32 },
    Type(String),
    Key(String),
}

impl Step {
    pub fn line(&self) -> String {
        match self {
            Step::Click { target, app, right, double, x, y } => {
                let what = if *double { "double-click" } else if *right { "right-click" } else { "click" };
                let place = if target.is_empty() { format!("at {x},{y} (0-10000 of the screen)") } else { format!("\"{target}\"") };
                format!("{what} {place}{}", if app.is_empty() { String::new() } else { format!(" in {app}") })
            }
            Step::Type(text) => format!("type \"{text}\""),
            Step::Key(keys) => format!("press {keys}"),
        }
    }
}

/// Raw events → steps: characters join into typed text (Backspace edits it), a second click on
/// the same target within half a second is a double-click, nothing typed into a password field
/// survives, and Nova's own windows are skipped.
pub fn steps(events: &[Event]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    let mut in_password = false;
    let mut last_click: Option<(String, u64)> = None;
    for event in events {
        match event {
            Event::Click { nova: true, .. } => {}
            Event::Click { name, role, app, x, y, right, password, at_ms, .. } => {
                in_password = *password;
                let target = if name.trim().is_empty() { String::new() } else { format!("{}{}", name.trim(), if role.is_empty() { String::new() } else { format!(" ({role})") }) };
                if let (false, Some((previous, at)), Some(Step::Click { double, target: last_target, .. })) = (*right, &last_click, out.last_mut()) {
                    if *previous == target && at_ms.saturating_sub(*at) <= 500 && *last_target == target {
                        *double = true;
                        last_click = None;
                        continue;
                    }
                }
                last_click = Some((target.clone(), *at_ms));
                out.push(Step::Click { target, app: app.trim_end_matches(".exe").to_string(), right: *right, double: false, x: *x, y: *y });
            }
            Event::Char(c) => {
                if in_password {
                    continue;
                }
                match out.last_mut() {
                    Some(Step::Type(text)) => text.push(*c),
                    _ => out.push(Step::Type(c.to_string())),
                }
            }
            Event::Key(key) if key == "backspace" => match out.last_mut() {
                Some(Step::Type(text)) if !in_password => {
                    text.pop();
                    if text.is_empty() {
                        out.pop();
                    }
                }
                _ if in_password => {}
                _ => out.push(Step::Key(key.clone())),
            },
            Event::Key(key) => {
                if in_password && key != "enter" && key != "tab" {
                    continue;
                }
                out.push(Step::Key(key.clone()));
            }
        }
    }
    out
}

/// What the model is asked to turn a recording into.
pub fn skill_prompt(title: &str, steps: &[Step]) -> String {
    let list = steps.iter().enumerate().map(|(i, s)| format!("{}. {}", i + 1, s.line())).collect::<Vec<_>>().join("\n");
    format!(
        "The user just showed you how to do something on their computer{}. This is what they did, in order:\n{list}\n\n\
Write it as a reusable skill. Reply with JSON only: {{\"name\": \"2-5 words\", \"description\": \"one line: when to use this\", \
\"steps\": \"Markdown numbered steps for you to repeat it with the computer tool\"}}. In the steps, name each click target by its \
visible text, keep typed text exactly (but if it is clearly something that changes each time, like a date or a name, say to ask \
the user for it), add a short wait where a window or page has to open, and drop slips the user corrected.",
        if title.trim().is_empty() { String::new() } else { format!(" (they called it \"{}\")", title.trim()) }
    )
}

/// The model's JSON → (name, description, steps), tolerating a code fence around it.
pub fn parse_skill(raw: &str) -> Option<(String, String, String)> {
    let text = raw.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: serde_json::Value = serde_json::from_str(&text[start..=end]).ok()?;
    let get = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    Some((get("name")?, get("description").unwrap_or_default(), get("steps")?))
}

// ---------- recording (Windows) ----------

static RECORDING: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static STARTED: Mutex<Option<(Instant, String)>> = Mutex::new(None);
/// A click to name: its index in EVENTS, the screen point, and when it happened.
type ClickToName = (usize, i32, i32, u64);
static CLICKS: OnceLock<Mutex<Sender<ClickToName>>> = OnceLock::new();

pub fn recording() -> bool {
    RECORDING.load(Ordering::Acquire)
}

pub fn count() -> usize {
    EVENTS.lock().map(|events| steps(&events).len()).unwrap_or(0)
}

/// True when the recording has run past its limit (the scheduler stops it).
pub fn overdue() -> bool {
    STARTED.lock().ok().and_then(|s| s.as_ref().map(|(at, _)| at.elapsed() > MAX_RECORDING)).unwrap_or(false)
}

#[cfg(windows)]
pub fn start(title: &str) -> Result<(), String> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, MSG, WH_KEYBOARD_LL, WH_MOUSE_LL};
    if RECORDING.swap(true, Ordering::AcqRel) {
        return Err("Nova is already watching.".into());
    }
    EVENTS.lock().unwrap().clear();
    *STARTED.lock().unwrap() = Some((Instant::now(), title.trim().chars().take(60).collect()));
    // Click targets are named a moment after the click, off the hook thread (hooks must be fast).
    CLICKS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<ClickToName>();
        std::thread::spawn(move || {
            let Ok(_com) = crate::desktop::Com::init() else { return };
            let Ok(uia) = crate::desktop::automation() else { return };
            for (index, x, y, _) in rx {
                let point = windows::Win32::Foundation::POINT { x, y };
                let (name, role, password) = unsafe {
                    match uia.ElementFromPoint(point) {
                        Ok(element) => (
                            element.CurrentName().map(|n| n.to_string()).unwrap_or_default().chars().take(80).collect::<String>(),
                            element.CurrentLocalizedControlType().map(|n| n.to_string()).unwrap_or_default(),
                            element.CurrentIsPassword().map(|p| p.as_bool()).unwrap_or(false),
                        ),
                        Err(_) => (String::new(), String::new(), false),
                    }
                };
                let (app, _) = crate::desktop::foreground_at(point);
                let nova = app.to_lowercase().starts_with("nova");
                if let Ok(mut events) = EVENTS.lock() {
                    if let Some(Event::Click { name: n, role: r, app: a, password: p, nova: own, .. }) = events.get_mut(index) {
                        *n = if password { String::new() } else { name };
                        *r = role;
                        *a = app;
                        *p = password;
                        *own = nova;
                    }
                }
            }
        });
        Mutex::new(tx)
    });
    std::thread::spawn(|| unsafe {
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Release);
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
        let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), module, 0);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if let Ok(hook) = mouse {
            let _ = UnhookWindowsHookEx(hook);
        }
        if let Ok(hook) = keys {
            let _ = UnhookWindowsHookEx(hook);
        }
    });
    Ok(())
}

/// Stops recording and returns the steps and the title it was started with.
#[cfg(windows)]
pub fn stop() -> Result<(String, Vec<Step>), String> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
    if !RECORDING.swap(false, Ordering::AcqRel) {
        return Err("Nova isn't watching right now.".into());
    }
    let thread = HOOK_THREAD.swap(0, Ordering::AcqRel);
    if thread != 0 {
        unsafe { let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)); }
    }
    // Let the last click's name resolve.
    std::thread::sleep(Duration::from_millis(250));
    let title = STARTED.lock().unwrap().take().map(|(_, title)| title).unwrap_or_default();
    let events = std::mem::take(&mut *EVENTS.lock().unwrap());
    Ok((title, steps(&events)))
}

#[cfg(windows)]
fn push(event: Event) -> Option<usize> {
    let mut events = EVENTS.lock().ok()?;
    if events.len() >= MAX_EVENTS {
        return None;
    }
    events.push(event);
    Some(events.len() - 1)
}

#[cfg(windows)]
unsafe extern "system" fn mouse_proc(code: i32, wparam: windows::Win32::Foundation::WPARAM, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetSystemMetrics, MSLLHOOKSTRUCT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_LBUTTONDOWN, WM_RBUTTONDOWN};
    if code >= 0 && RECORDING.load(Ordering::Acquire) {
        let message = wparam.0 as u32;
        if message == WM_LBUTTONDOWN || message == WM_RBUTTONDOWN {
            let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let (left, top) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)) };
            let (width, height) = unsafe { (GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1)) };
            let x = ((info.pt.x - left) as i64 * 10000 / width as i64).clamp(0, 10000) as u32;
            let y = ((info.pt.y - top) as i64 * 10000 / height as i64).clamp(0, 10000) as u32;
            let at_ms = info.time as u64;
            if let Some(index) = push(Event::Click { name: String::new(), role: String::new(), app: String::new(), x, y, right: message == WM_RBUTTONDOWN, password: false, at_ms, nova: false }) {
                if let Some(sender) = CLICKS.get() {
                    let _ = sender.lock().map(|tx| tx.send((index, info.pt.x, info.pt.y, at_ms)));
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(windows)]
unsafe extern "system" fn key_proc(code: i32, wparam: windows::Win32::Foundation::WPARAM, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_SYSKEYDOWN};
    if code >= 0 && RECORDING.load(Ordering::Acquire) && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = info.vkCode as u16;
        let held = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
        let (ctrl, alt, shift, win) = (held(VK_CONTROL), held(VK_MENU), held(VK_SHIFT), held(VK_LWIN) || held(VK_RWIN));
        let modifier = [VK_CONTROL.0, VK_LCONTROL.0, VK_RCONTROL.0, VK_MENU.0, VK_LMENU.0, VK_RMENU.0, VK_SHIFT.0, VK_LSHIFT.0, VK_RSHIFT.0, VK_LWIN.0, VK_RWIN.0].contains(&vk);
        let named = match VIRTUAL_KEY(vk) {
            VK_RETURN => Some("enter"), VK_TAB => Some("tab"), VK_BACK => Some("backspace"), VK_ESCAPE => Some("escape"),
            VK_DELETE => Some("delete"), VK_UP => Some("up"), VK_DOWN => Some("down"), VK_LEFT => Some("left"), VK_RIGHT => Some("right"),
            VK_HOME => Some("home"), VK_END => Some("end"), VK_PRIOR => Some("pageup"), VK_NEXT => Some("pagedown"),
            _ => None,
        };
        if !modifier {
            if ctrl || alt || win {
                // A chord. Nova's own (Ctrl+Alt+V and friends) are how the user talks to Nova,
                // not part of what they're showing it.
                let keys = crate::shortcuts::get();
                let chord = crate::shortcuts::Chord { ctrl, alt, shift, win, key: vk };
                let own = [keys.summon, keys.ask, keys.snip, keys.voice, keys.generate, keys.live].contains(&chord);
                let name = named.map(str::to_string).or_else(|| {
                    let c = (vk as u8) as char;
                    (c.is_ascii_alphanumeric()).then(|| c.to_ascii_lowercase().to_string())
                        .or_else(|| (0x70..=0x7b).contains(&vk).then(|| format!("f{}", vk - 0x6f)))
                });
                if let (false, Some(name)) = (own, name) {
                    let mut parts = Vec::new();
                    if ctrl { parts.push("ctrl"); }
                    if alt { parts.push("alt"); }
                    if shift { parts.push("shift"); }
                    if win { parts.push("win"); }
                    push(Event::Key(format!("{}+{name}", parts.join("+"))));
                }
            } else if let Some(name) = named {
                push(Event::Key(name.to_string()));
            } else {
                // A character, through the layout of the app being typed into.
                let mut state = [0u8; 256];
                if shift { state[VK_SHIFT.0 as usize] = 0x80; }
                if unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 == 1 { state[VK_CAPITAL.0 as usize] = 1; }
                let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) };
                let mut buffer = [0u16; 4];
                // Flag 4: don't disturb the keyboard state the app itself relies on.
                let n = unsafe { ToUnicodeEx(vk as u32, info.scanCode, &state, &mut buffer, 4, Some(layout)) };
                if n == 1 {
                    if let Some(c) = char::from_u32(buffer[0] as u32).filter(|c| !c.is_control()) {
                        push(Event::Char(c));
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(name: &str, at_ms: u64) -> Event {
        Event::Click { name: name.into(), role: "button".into(), app: "notepad.exe".into(), x: 10, y: 20, right: false, password: false, at_ms, nova: false }
    }

    #[test]
    fn a_recording_becomes_readable_steps() {
        let mut events = vec![click("File", 0)];
        events.push(click("Save As", 2000));
        "helo".chars().for_each(|c| events.push(Event::Char(c)));
        events.push(Event::Key("backspace".into()));
        "lo world".chars().for_each(|c| events.push(Event::Char(c)));
        events.push(Event::Key("ctrl+s".into()));
        let lines: Vec<String> = steps(&events).iter().map(Step::line).collect();
        assert_eq!(lines, [
            "click \"File (button)\" in notepad",
            "click \"Save As (button)\" in notepad",
            "type \"hello world\"",
            "press ctrl+s",
        ]);
    }

    #[test]
    fn double_clicks_join_and_passwords_and_nova_are_left_out() {
        let mut events = vec![click("report.docx", 0), click("report.docx", 300)];
        events.push(Event::Click { name: String::new(), role: "edit".into(), app: "chrome.exe".into(), x: 1, y: 1, right: false, password: true, at_ms: 5000, nova: false });
        "hunter2".chars().for_each(|c| events.push(Event::Char(c)));
        events.push(Event::Key("enter".into()));
        events.push(Event::Click { name: "Nova".into(), role: String::new(), app: "NovaStars.exe".into(), x: 1, y: 1, right: false, password: false, at_ms: 9000, nova: true });
        let out = steps(&events);
        assert!(matches!(&out[0], Step::Click { double: true, .. }));
        assert!(!out.iter().any(|s| matches!(s, Step::Type(_))), "nothing typed into a password field survives");
        assert_eq!(out.last(), Some(&Step::Key("enter".into())));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn the_models_skill_json_is_read_even_inside_a_fence() {
        let raw = "```json\n{\"name\": \"Export as PDF\", \"description\": \"When asked to export\", \"steps\": \"1. Click File\"}\n```";
        assert_eq!(parse_skill(raw), Some(("Export as PDF".into(), "When asked to export".into(), "1. Click File".into())));
        assert_eq!(parse_skill("no json here"), None);
        assert!(skill_prompt("export pdf", &[Step::Key("ctrl+p".into())]).contains("1. press ctrl+p"));
    }
}
