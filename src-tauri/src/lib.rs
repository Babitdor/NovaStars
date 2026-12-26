use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

// Tauri's Windows resource carries the comctl32 v6 activation manifest. `tauri-build` links it
// into binaries only; the lib test harness needs the same resource or it binds comctl32 5.82 and
// dies before `main` on v6-only imports such as `TaskDialogIndirect`.
#[cfg(all(windows, test))]
#[link(name = "resource", kind = "static")]
extern "C" {}

mod agent;
mod agents;
mod audit;
#[cfg(windows)]
mod browser;
mod compaction;
mod mcp_oauth;
mod orchestrator;
#[cfg(windows)]
mod terminal;
mod brain;
mod cards;
mod companion;
#[cfg(windows)]
mod computer;
mod conversation;
mod day;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod kokoro;
mod canary_install;
mod download;
mod focus;
#[cfg(windows)]
mod kokoro_install;
mod links;
mod llm;
mod mcp;
mod memory;
mod motion;
#[cfg(windows)]
mod perception;
#[cfg(windows)]
mod receipts;
mod reminders;
mod safety;
#[cfg(windows)]
mod screen;
mod tasks;
#[cfg(windows)]
mod screen_tools;
mod shortcuts;
mod skills;
mod stuck;
mod teach;
mod sync;
mod tools;
#[cfg(windows)]
mod tts;
mod voice;
mod wake;
mod web;
#[cfg(windows)]
mod window_capture;

#[cfg(windows)]
#[derive(Default)]
struct PreviousForeground(std::sync::atomic::AtomicIsize);

/// Confirmations the agent is waiting on: the loop parks on a channel and the panel's
/// Allow/Don't-allow click resolves it. A parked ask that is never answered expires in the loop.
#[derive(Default)]
struct PendingAsks(Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<bool>>>);

use tasks::TaskState;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Follow,
    Pin,
}

/// Everything Nova persists between restarts: movement preference plus the task board.
/// Model/API settings live separately in settings.json.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub mode: Mode,
    pub paused: bool,
    /// The single task older versions kept; moved onto the board when the store loads.
    #[serde(skip_serializing)]
    pub task: TaskState,
    pub board: tasks::TaskBoard,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            mode: Mode::Follow,
            paused: false,
            task: TaskState::default(),
            board: tasks::TaskBoard::default(),
        }
    }
}

pub type SharedStore = Arc<Mutex<Store>>;

#[cfg(windows)]
const OFFSET_PX: i32 = 24;
#[cfg(windows)]
const MARGIN_PX: i32 = 16;
/// ~60 FPS; interpolation keeps motion smooth well inside the 30-60 FPS band.
#[cfg(windows)]
const FRAME_MS: u64 = 16;

#[cfg(windows)]
mod follow {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tauri::{Emitter, Manager};

    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, VK_LBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, GetWindowRect, PeekMessageW, SetWindowPos, MSG,
        PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WM_HOTKEY,
    };

    use super::{Mode, SharedStore, FRAME_MS, MARGIN_PX, OFFSET_PX};

    /// Cursor-follow thread: drives Nova toward the cursor in physical pixels
    /// (SetWindowPos directly on the HWND), so mixed-DPI multi-monitor setups
    /// stay consistent without logical->physical conversion.
    pub fn spawn(window: tauri::WebviewWindow, store: SharedStore) {
        std::thread::spawn(move || run(window, store));
    }

    pub(super) fn work_area(pt: POINT, primary: bool) -> MONITORINFO {
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = unsafe {
            MonitorFromPoint(
                pt,
                if primary {
                    MONITOR_DEFAULTTOPRIMARY
                } else {
                    MONITOR_DEFAULTTONEAREST
                },
            )
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut mi);
        }
        mi
    }

    pub(super) fn fullscreen_on(window: HWND, monitor: RECT) -> bool {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(window, &mut rect) }.is_ok()
            && rect.left <= monitor.left
            && rect.top <= monitor.top
            && rect.right >= monitor.right
            && rect.bottom >= monitor.bottom
    }

    fn run(window: tauri::WebviewWindow, store: SharedStore) {
        // Rebuild the HWND from its raw pointer so our windows-crate version
        // never has to match tauri's internal one.
        let Ok(tauri_hwnd) = window.hwnd() else {
            return;
        };
        let hwnd = HWND(tauri_hwnd.0);

        // Focusability follows the pointer here rather than in the webview:
        // WebView2 never fires `mouseenter` on the window object (verified with
        // CDP counters), which left Nova permanently non-activating and
        // impossible to click into. The thread already knows where the cursor is.
        let mut interactive = None;
        let expanded = window.state::<Arc<AtomicBool>>().inner().clone();
        let previous = window.state::<crate::PreviousForeground>();
        let attention = window.state::<crate::desktop::Attention>();
        // The registered chords (summon, snip, ask, live) come from settings via `shortcuts`. They
        // are bound to this thread, so a changed set is re-registered here, between frames.
        let register = || {
            let keys = crate::shortcuts::get();
            let mut failed = Vec::new();
            for (id, chord, fallback) in [
                (70, keys.summon, "Click Nova to open it."),
                (72, keys.snip, "Snip from the panel instead."),
                (73, keys.ask, "Hold Alt over the region instead."),
                (74, keys.live, "Start a Live call from the panel instead."),
                // The selection arc's three actions, for the keyboard (the arc can't take focus).
                (75, crate::shortcuts::parse("Ctrl+Alt+1").expect("fixed chord"), "Click Translate instead."),
                (76, crate::shortcuts::parse("Ctrl+Alt+2").expect("fixed chord"), "Click Search instead."),
                (77, crate::shortcuts::parse("Ctrl+Alt+3").expect("fixed chord"), "Click Explain instead."),
            ] {
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                    if RegisterHotKey(None, id, chord.hot_mods(), u32::from(chord.key)).is_err() {
                        failed.push(format!("{} is already in use. {fallback}", crate::shortcuts::label(&chord)));
                    }
                }
            }
            for message in failed {
                let _ = window.emit("nova-desktop-error", message);
            }
            crate::shortcuts::version()
        };
        let mut registered = register();
        let mut last_point = POINT::default();
        let mut last_moved = Instant::now();
        let mut dock_until = Instant::now();
        let mut alert_until = Instant::now();
        let mut click_through = false;
        let mut last_frame = Instant::now();
        let (mut vx, mut vy) = (0.0, 0.0);
        let (mut remainder_x, mut remainder_y) = (0.0, 0.0);

        loop {
            std::thread::sleep(Duration::from_millis(FRAME_MS));
            let now = Instant::now();
            let dt = now.duration_since(last_frame).as_secs_f64();
            last_frame = now;
            let mut message = MSG::default();
            if crate::shortcuts::version() != registered {
                registered = register();
            }
            let pressed = if unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool() {
                message.wParam.0 as i32
            } else {
                0
            };
            let summon = pressed == 70;
            let ask = pressed == 73;
            if pressed == 74 {
                let _ = window.emit("nova-live-toggle", ());
            }
            if (75..=77).contains(&pressed) {
                let _ = window.emit("nova-selection-key", pressed - 75);
            }
            // Handled before the hidden-window bail-out below: the whole point of this chord is
            // that it works without opening the panel first.
            if pressed == 72 {
                // A capture takes tens of milliseconds; the follow loop must not stall on it.
                let app = window.app_handle().clone();
                std::thread::spawn(move || crate::screen::snip_hotkey(&app));
            }
            let foreground = unsafe { GetForegroundWindow() };
            if !foreground.is_invalid() && foreground != hwnd {
                previous.0.store(foreground.0 as isize, Ordering::Release);
            }
            if !window.is_visible().unwrap_or(false) && !summon && !ask {
                continue;
            }
            if summon || ask {
                if click_through && window.set_ignore_cursor_events(false).is_ok() {
                    click_through = false;
                }
                let _ = window.show();
            }

            let (mode, paused) = {
                let s = store.lock().unwrap();
                (s.mode, s.paused)
            };

            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
                continue;
            }
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;

            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_err() {
                continue;
            }
            if summon || ask {
                let mi = work_area(pt, false);
                let x = (pt.x + OFFSET_PX)
                    .clamp(mi.rcWork.left, (mi.rcWork.right - w).max(mi.rcWork.left));
                let y = (pt.y + OFFSET_PX)
                    .clamp(mi.rcWork.top, (mi.rcWork.bottom - h).max(mi.rcWork.top));
                let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
                let _ = window.set_focusable(true);
                let _ = window.set_focus();
                if summon {
                    let _ = window.emit("nova-command", ());
                }
                if ask {
                    // UIA, capture, and OCR can take longer than a frame; park them on a thread
                    // so the cursor spring keeps its 60 FPS promise.
                    let app = window.app_handle().clone();
                    std::thread::spawn(move || {
                        let result = crate::desktop::inspect_at_cursor();
                        let _ = app.emit_to("main", "nova-ask-pointer", result);
                    });
                }
                continue;
            }
            let distance = f64::from(pt.x - last_point.x).hypot(f64::from(pt.y - last_point.y));
            if distance > 0.0 {
                last_moved = now;
            }
            if distance / dt.max(0.001) > 2400.0 {
                dock_until = now + Duration::from_millis(700);
            }
            last_point = pt;
            let inside =
                pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom;
            // Where the user last pointed outside Nova: the field "type it here" means.
            if !inside {
                crate::computer::note_pointer(pt.x, pt.y);
            }
            let mi = work_area(pt, false);
            let fullscreen = foreground != hwnd && fullscreen_on(foreground, mi.rcMonitor);
            let passing = fullscreen && !expanded.load(Ordering::Acquire);
            if passing != click_through && window.set_ignore_cursor_events(passing).is_ok() {
                click_through = passing;
            }

            if expanded.load(Ordering::Acquire) {
                interactive = None;
                vx = 0.0;
                vy = 0.0;
                continue;
            }

            if Some(inside) != interactive {
                // Never yank focusability away while Nova has focus, or typing
                // breaks the moment the pointer drifts off the card.
                if inside || !window.is_focused().unwrap_or(false) {
                    let _ = window.set_focusable(inside);
                    interactive = Some(inside);
                }
            }

            if attention.0.swap(false, Ordering::AcqRel) {
                alert_until = now + Duration::from_secs(3);
            }
            let alerting = now < alert_until && !fullscreen;
            let (target_x, target_y) = if mode == Mode::Pin && !alerting && !fullscreen {
                // Fallback: dock in the bottom-right of the primary work area.
                let mi = work_area(POINT::default(), true);
                (
                    mi.rcWork.right - MARGIN_PX - w,
                    mi.rcWork.bottom - MARGIN_PX - h,
                )
            } else {
                if paused && !alerting && !fullscreen {
                    vx = 0.0;
                    vy = 0.0;
                    continue;
                }
                // Freeze while the cursor is over Nova so buttons never dodge.
                if inside && !fullscreen {
                    vx = 0.0;
                    vy = 0.0;
                    continue;
                }
                // Pause tracking while the left mouse button is held down.
                if unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } < 0 {
                    vx = 0.0;
                    vy = 0.0;
                    continue;
                }

                let mut tx = pt.x + OFFSET_PX;
                let mut ty = pt.y + OFFSET_PX;
                // Flip left/up near work-area edges; clamp as a last resort.
                if tx + w > mi.rcWork.right {
                    tx = pt.x - OFFSET_PX - w;
                }
                if ty + h > mi.rcWork.bottom {
                    ty = pt.y - OFFSET_PX - h;
                }
                tx = tx.max(mi.rcWork.left).min(mi.rcWork.right - w);
                ty = ty.max(mi.rcWork.top).min(mi.rcWork.bottom - h);
                if (now < dock_until && !alerting) || fullscreen {
                    let edges = [
                        ((tx - mi.rcWork.left).abs(), mi.rcWork.left + MARGIN_PX, ty),
                        (
                            (mi.rcWork.right - w - tx).abs(),
                            mi.rcWork.right - w - MARGIN_PX,
                            ty,
                        ),
                        ((ty - mi.rcWork.top).abs(), tx, mi.rcWork.top + MARGIN_PX),
                        (
                            (mi.rcWork.bottom - h - ty).abs(),
                            tx,
                            mi.rcWork.bottom - h - MARGIN_PX,
                        ),
                    ];
                    if let Some((_, x, y)) = edges.into_iter().min_by_key(|e| e.0) {
                        tx = x;
                        ty = y;
                    }
                } else if now.duration_since(last_moved).as_secs_f64() > 0.8 {
                    let phase = now.duration_since(last_moved).as_secs_f64();
                    tx += (phase.sin() * 3.0) as i32;
                    ty += ((phase * 0.7).cos() * 2.0) as i32;
                }
                tx = tx.clamp(mi.rcWork.left, (mi.rcWork.right - w).max(mi.rcWork.left));
                ty = ty.clamp(mi.rcWork.top, (mi.rcWork.bottom - h).max(mi.rcWork.top));
                (tx, ty)
            };

            // Integrate from the live window position so external moves don't accumulate drift.
            let (nx, next_vx) =
                crate::motion::spring(f64::from(rect.left) + remainder_x, vx, target_x.into(), dt);
            let (ny, next_vy) =
                crate::motion::spring(f64::from(rect.top) + remainder_y, vy, target_y.into(), dt);
            (vx, vy) = (next_vx, next_vy);
            // Preserve fractions so integer window coordinates don't stall the spring near its target.
            (remainder_x, remainder_y) = (nx - nx.round(), ny - ny.round());
            let (nx, ny) = (nx.round() as i32, ny.round() as i32);
            if nx == rect.left && ny == rect.top {
                continue;
            }
            unsafe {
                // Order is owned by alwaysOnTop in tauri.conf.json, so keep
                // SWP_NOZORDER (an insert-after value would be ignored anyway).
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
}

/// Collapsed dot and the panel it expands into (logical px). Mirrors styles.css.
const DOT_W: f64 = 76.0;
const DOT_H: f64 = 76.0;
/// The companion is 360 wide; Setup and the first-run tour use the extra room for their page list.
const PANEL_W: f64 = 600.0;
const PANEL_H: f64 = 560.0;

/// The window *is* the widget: a 76px dot that grows into the panel, so no
/// invisible transparent area is left around the dot swallowing clicks.
fn resize_window(app: &AppHandle, expanded: bool, height: f64, width: f64) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "Nova's window is gone.".to_string())?;
    let (w, h) = if expanded {
        let max_height = window
            .current_monitor()
            .ok()
            .flatten()
            .map_or(PANEL_H, |monitor| {
                (f64::from(monitor.work_area().size.height) / monitor.scale_factor())
                    .clamp(DOT_H, PANEL_H)
            });
        (width.clamp(DOT_W, PANEL_W), height.clamp(44.0, max_height))
    } else {
        (DOT_W, DOT_H)
    };
    window
        .set_size(tauri::Size::Logical(tauri::LogicalSize::new(w, h)))
        .map_err(|e| e.to_string())?;
    keep_on_screen(&window)
}

fn keep_on_screen(window: &tauri::WebviewWindow) -> Result<(), String> {
    if let Some(monitor) = window.current_monitor().map_err(|e| e.to_string())? {
        let area = monitor.work_area();
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let position = window.outer_position().map_err(|e| e.to_string())?;
        let x = position.x.clamp(
            area.position.x,
            (area.position.x + area.size.width as i32 - size.width as i32).max(area.position.x),
        );
        let y = position.y.clamp(
            area.position.y,
            (area.position.y + area.size.height as i32 - size.height as i32).max(area.position.y),
        );
        window
            .set_position(tauri::PhysicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_expanded(
    app: AppHandle,
    expanded: bool,
    height: f64,
    width: f64,
    activate: bool,
) -> Result<(), String> {
    if !height.is_finite() || !width.is_finite() {
        return Err("Invalid companion size.".into());
    }
    let state = app.state::<Arc<AtomicBool>>();
    let was_expanded = state.swap(expanded, Ordering::AcqRel);
    if let Err(error) = resize_window(&app, expanded, height, width) {
        state.store(was_expanded, Ordering::Release);
        return Err(error);
    }
    if expanded && (activate || !was_expanded) {
        if let Some(window) = app.get_webview_window("main") {
            window.set_focusable(activate).map_err(|e| e.to_string())?;
            if activate {
                window.set_focus().map_err(|e| e.to_string())?;
            }
        }
    }
    #[cfg(windows)]
    if was_expanded && !expanded {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, IsWindow, SetForegroundWindow,
        };
        if let Some(window) = app.get_webview_window("main") {
            let target = app.state::<PreviousForeground>().0.load(Ordering::Acquire);
            let target = windows::Win32::Foundation::HWND(target as _);
            if let Ok(hwnd) = window.hwnd() {
                unsafe {
                    if GetForegroundWindow().0 == hwnd.0 && IsWindow(Some(target)).as_bool() {
                        let _ = SetForegroundWindow(target);
                    }
                }
            }
        }
    }
    Ok(())
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|e| e.to_string())
}

fn state_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(data_dir(app)?.join("nova.json"))
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(data_dir(app)?.join("settings.json"))
}

/// Conversation memory lives beside settings, not inside the user's notes. It is Nova's own
/// bounded transcript, with its own switch and Forget button.
fn conversation_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(data_dir(app)?.join("conversations.json"))
}

fn read_or_default<T: serde::de::DeserializeOwned + Default>(path: PathBuf) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Temp file + rename: a crash mid-write must never truncate the user's only
/// copy of their steps or their API key.
fn write_atomic<T: Serialize>(path: PathBuf, value: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn load_store(app: &AppHandle) -> Store {
    let mut store: Store = state_path(app).map(read_or_default).unwrap_or_default();
    let old = std::mem::take(&mut store.task);
    store.board.migrate(&old);
    store
}

fn persist_store(app: &AppHandle, store: &Store) -> Result<(), String> {
    write_atomic(state_path(app)?, store)
}

fn persist_current(app: &AppHandle) {
    let snapshot = {
        let shared = app.state::<SharedStore>();
        let store = shared.lock().unwrap();
        store.clone()
    };
    let _ = persist_store(app, &snapshot);
}

pub(crate) fn current_settings(app: &AppHandle) -> llm::Settings {
    let mut settings = settings_path(app)
        .map(read_or_default::<llm::Settings>)
        .unwrap_or_default()
        .with_env();
    // A blank Canary folder is filled from the app's own download, so push-to-talk keeps working
    // if settings.json was lost or the folder was never saved.
    voice::resolve(&mut settings, crate::data_dir(app).ok());
    settings
}

/// What a request is grounded in: the app and window in front plus the local time. Empty when
/// the user turned it off, which is also what a machine without a desktop gets. In Cloud mode
/// that window title leaves the machine — that is the trade grounding is, so the panel shows the
/// same line it sends and the switch below turns both off at once.
fn grounding(settings: &llm::Settings) -> String {
    #[cfg(windows)]
    if settings.grounding {
        return desktop::live_state();
    }
    let _ = settings;
    String::new()
}

/// Changes the board, saves it, and tells every window (the agent may be the one changing it).
pub(crate) fn update_board<T>(app: &AppHandle, f: impl FnOnce(&mut tasks::TaskBoard) -> Result<T, String>) -> Result<T, String> {
    let shared = app.state::<SharedStore>();
    let mut store = shared.lock().unwrap();
    let out = f(&mut store.board)?;
    persist_store(app, &store)?;
    let _ = app.emit("nova-tasks", &store.board);
    Ok(out)
}

pub(crate) fn board(app: &AppHandle) -> tasks::TaskBoard {
    app.state::<SharedStore>().lock().unwrap().board.clone()
}

fn push_state(app: &AppHandle) {
    let (mode, paused) = {
        let shared = app.state::<SharedStore>();
        let store = shared.lock().unwrap();
        (store.mode, store.paused)
    };
    let _ = app.emit(
        "nova-state",
        serde_json::json!({ "mode": mode, "paused": paused }),
    );
}


#[tauri::command]
fn set_mode(app: AppHandle, mode: Mode) -> Result<(), String> {
    {
        let shared = app.state::<SharedStore>();
        let mut store = shared.lock().unwrap();
        store.mode = mode;
        if mode == Mode::Pin {
            store.paused = false;
        }
    }
    persist_current(&app);
    push_state(&app);
    Ok(())
}

#[tauri::command]
fn set_paused(app: AppHandle, paused: bool) -> Result<(), String> {
    {
        let shared = app.state::<SharedStore>();
        let mut store = shared.lock().unwrap();
        store.paused = paused;
    }
    persist_current(&app);
    push_state(&app);
    Ok(())
}

/// One round trip for everything the UI needs on mount, so the header never
/// guesses (and mislabels a restored Pin as "Following").
#[derive(Clone, Serialize)]
pub struct View {
    pub mode: Mode,
    pub paused: bool,
    pub board: tasks::TaskBoard,
}

#[tauri::command]
fn get_view(app: AppHandle) -> View {
    let shared = app.state::<SharedStore>();
    let store = shared.lock().unwrap();
    View {
        mode: store.mode,
        paused: store.paused,
        board: store.board.clone(),
    }
}

/// Nova plans the steps with the saved Local / Auto / Cloud model; `tiny` asks for 2-5 minute
/// steps, otherwise 10-30 minute ones. The new task becomes the active one.
#[tauri::command]
async fn plan_task(app: AppHandle, goal: String, tiny: bool) -> Result<tasks::TaskBoard, String> {
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Give Nova something to work with first.".to_string());
    }
    let routed = companion::route_saved(&current_settings(&app))?;
    let planned = goal.clone();
    let texts = tauri::async_runtime::spawn_blocking(move || llm::decompose(&routed, &planned, tiny))
        .await
        .map_err(|e| format!("Nova couldn't finish that: {e}"))??;
    update_board(&app, |board| board.add(TaskState::from_texts(&goal, texts)))?;
    Ok(board(&app))
}

/// A task with the user's own steps, one per line — no model involved.
#[tauri::command]
fn add_task(app: AppHandle, goal: String, steps: Vec<String>) -> Result<tasks::TaskBoard, String> {
    update_board(&app, |board| board.add(TaskState::from_texts(&goal, steps)))?;
    Ok(board(&app))
}

/// Everything the Tasks tab can do to a task, in one place.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TaskEdit {
    Done,
    Skip,
    Undo,
    Activate,
    Delete,
    Toggle { step: u64, done: bool },
    Rename { step: u64, text: String },
    Remove { step: u64 },
    Add { text: String },
}

#[tauri::command]
fn edit_task(app: AppHandle, id: u64, edit: TaskEdit) -> Result<tasks::TaskBoard, String> {
    update_board(&app, |board| {
        if let TaskEdit::Activate = edit {
            return Ok(board.activate(id));
        }
        if let TaskEdit::Delete = edit {
            return Ok(board.delete(id));
        }
        let task = board.get_mut(id).ok_or("That task is gone.")?;
        Ok(match edit {
            TaskEdit::Done => task.complete_current().is_some(),
            TaskEdit::Skip => task.skip_current(),
            TaskEdit::Undo => task.undo(),
            TaskEdit::Toggle { step, done } => task.set_done(step, done),
            TaskEdit::Rename { step, text } => task.rename(step, &text),
            TaskEdit::Remove { step } => task.remove(step),
            TaskEdit::Add { text } => task.add(&text),
            TaskEdit::Activate | TaskEdit::Delete => unreachable!(),
        })
    })?;
    Ok(board(&app))
}

/// "Smaller": the model splits the revealed step of a task into 2-3 tinier ones.
#[tauri::command]
async fn split_task_step(app: AppHandle, id: u64) -> Result<tasks::TaskBoard, String> {
    let step = board(&app)
        .tasks
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.current().map(|s| s.text.clone()))
        .ok_or_else(|| "Nothing to split right now.".to_string())?;
    let routed = companion::route_saved(&current_settings(&app))?;
    let texts = tauri::async_runtime::spawn_blocking(move || llm::split_step(&routed, &step))
        .await
        .map_err(|e| format!("Nova couldn't finish that: {e}"))??;
    update_board(&app, |board| {
        let task = board.get_mut(id).ok_or("That task is gone.")?;
        Ok(task.replace_current(texts))
    })?;
    Ok(board(&app))
}

#[tauri::command]
fn load_settings(app: AppHandle) -> llm::Settings {
    current_settings(&app).adopt_legacy_cloud()
}

/// The line the panel shows under the palette. The switch is checked here as well as in
/// `ask_companion`, so the panel can never display a window title a request would not send.
#[tauri::command]
fn live_state(app: AppHandle) -> String {
    grounding(&current_settings(&app))
}

/// Endpoint/model defaults for the settings popover, so the frontend doesn't
/// keep its own copy of them.
#[tauri::command]
fn provider_defaults(provider: llm::Provider) -> llm::Settings {
    llm::Settings::for_provider(provider)
}

/// Settings (including the API key) stay in app_data_dir, never in the repo.
#[tauri::command]
fn save_settings(app: AppHandle, settings: llm::Settings) -> Result<(), String> {
    // Hand-edited files come through here too, so this is where a custom action gets trimmed
    // and capped: the panel must not be the only guard on what a chip may say.
    let settings = settings.sanitized();
    companion::route(&settings, companion::Action::Ask)?;
    if !settings.canary_model.trim().is_empty()
        && !voice::model_dir_valid(std::path::Path::new(settings.canary_model.trim()))
    {
        return Err("The Canary model folder needs an encoder, a decoder and vocab.txt.".into());
    }
    shortcuts::apply(&settings.shortcuts)?;
    write_atomic(settings_path(&app)?, &settings)?;
    #[cfg(windows)]
    {
        let mut spoken = settings.with_env();
        voice::resolve(&mut spoken, crate::data_dir(&app).ok());
        desktop::configure_voice(&spoken);
    }
    Ok(())
}

/// Read-aloud is a setting of its own, so the panel can flip it without opening Setup.
#[tauri::command]
fn speech_enabled(app: AppHandle) -> bool {
    current_settings(&app).speak_replies
}

#[tauri::command]
fn set_speech(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = current_settings(&app);
    settings.speak_replies = enabled;
    write_atomic(settings_path(&app)?, &settings)
}

/// Silence on the Rust side: stop the sentence-streamed speaker and purge SAPI. The renderer
/// calls its own `stopStream` alongside this command.
#[tauri::command]
fn stop_speaking() {
    #[cfg(windows)]
    tts::stop_streaming();
}

/// The panel asks for this after a reply that did not use streaming speech; the flag is checked
/// here so a stale panel cannot make Nova talk. A streaming speaker reports ownership in `Reply`,
/// even when it had no speakable sentences or was interrupted, so this fallback cannot double-speak.
#[cfg(windows)]
#[tauri::command]
async fn speak_reply(app: AppHandle, text: String) -> Result<Option<tts::Audio>, String> {
    let settings = current_settings(&app);
    if !settings.speak_replies {
        return Ok(None);
    }
    spoken(&app, text, settings).await
}

/// The bubble's Speak button is an explicit click, so it does not wait for the opt-in flag.
#[cfg(windows)]
#[tauri::command]
async fn speak_text(app: AppHandle, text: String) -> Result<Option<tts::Audio>, String> {
    spoken(&app, text, current_settings(&app)).await
}

/// One dispatcher for both entry points. Cloud and local audio comes back for the renderer to
/// play; when an engine cannot speak, `tts` has already used the Windows voice and says why on
/// `nova-speech`, and `None` means there is nothing left to play.
#[cfg(windows)]
async fn spoken(
    app: &AppHandle,
    text: String,
    settings: llm::Settings,
) -> Result<Option<tts::Audio>, String> {
    if text.len() > 8192 {
        return Err("That text is too long to read aloud.".into());
    }
    let engine = settings.voice_engine;
    // Both the first start of the system voice and the HTTP round trip block.
    let (speech, notice) =
        tauri::async_runtime::spawn_blocking(move || tts::speak(&text, &settings))
            .await
            .map_err(|error| error.to_string())?;
    if let Some(message) = notice {
        // The system voice is the last resort: its failure is what the caller has always shown as
        // an error, and only a fallback is news the panel has to explain inline.
        if engine == llm::VoiceEngine::System {
            return Err(message);
        }
        let _ = app.emit(
            "nova-speech",
            serde_json::json!({ "engine": engine, "message": message }),
        );
    }
    Ok(match speech {
        tts::Speech::Audio(audio) => Some(audio),
        tts::Speech::System => None,
    })
}

#[tauri::command]
async fn test_provider(settings: llm::Settings, cloud: bool) -> Result<companion::Reply, String> {
    let settings = settings.with_env();
    tauri::async_runtime::spawn_blocking(move || {
        let action = if cloud {
            companion::Action::Reason
        } else {
            companion::Action::Ask
        };
        let delta = |_: &str| {};
        companion::answer_with(
            &settings,
            action,
            "Reply with exactly: Nova ready",
            "",
            "",
            None,
            Some(&delta),
            &agent::Hooks::none(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn ask_companion(
    app: AppHandle,
    action: companion::Action,
    prompt: String,
    context: String,
    image: Option<companion::Image>,
    chunks: tauri::ipc::Channel<String>,
) -> Result<companion::Reply, String> {
    let settings = current_settings(&app);
    // Read once, here: the window in front is only true for the moment of the request, and
    // `answer_with` stays a pure prompt builder that any machine can test.
    let ground = grounding(&settings);
    // Conversation memory is only for conversational actions. A grammar fix or a translation
    // must never reread (or write) the chat, and inline helpers never come through here at all.
    let conversational = action.conversational();
    let history = if settings.remember_chats && conversational {
        conversation_path(&app)
            .ok()
            .map(|path| conversation::recent(&path, conversation::MAX_HISTORY_CHARS))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let remember = settings.remember_chats && conversational;
    let memory_path = conversation_path(&app).ok();
    let action_name = action.as_str().to_string();
    let memory_prompt = prompt.clone();
    let mode = if conversational || action == companion::Action::Search {
        companion::RequestMode::MainAgent
    } else {
        companion::RequestMode::SingleShot
    };
    let (mut reply, spoke) = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
            static NEXT_SPEECH: AtomicU64 = AtomicU64::new(1);
            let id = NEXT_SPEECH.fetch_add(1, AtomicOrdering::Relaxed);
            let mut speaker = tts::start_streaming(&app, Some(id), &settings);
            let active_speaker = speaker.as_ref();
            let send = {
                let app = app.clone();
                move |text: &str| {
                    let _ = chunks.send(text.to_owned());
                    let _ = app.emit("nova-reply", serde_json::json!({ "id": id, "text": text }));
                    if let Some(speaker) = active_speaker {
                        speaker.feed(text);
                    }
                }
            };
            let on_tool = |name: &str, summary: &str| {
                let _ = app.emit("nova-tool", serde_json::json!({ "name": name, "summary": summary }));
            };
            let confirm = |summary: &str, detail: &str| confirm_with_user(&app, summary, detail);
            let answer = companion::answer_with_mode(
                mode, &settings, action, &prompt, &context, &ground, image, &history, Some(&send), &agent::Hooks {
                    app: Some(&app),
                    on_tool: Some(&on_tool),
                    confirm: Some(&confirm),
                    background: false,
                },
            )?;
            if remember {
                if let Some(path) = &memory_path {
                    let _ = conversation::record(
                        path,
                        &action_name,
                        &memory_prompt,
                        &answer.text,
                        &answer.model,
                        answer.local,
                    );
                }
            }
            let spoke = speaker.as_mut().map(|speaker| speaker.finish()).unwrap_or(false);
            Ok::<_, String>((answer, spoke))
        }
        #[cfg(not(windows))]
        {
            let send = |text: &str| { let _ = chunks.send(text.to_owned()); };
            let on_tool = |name: &str, summary: &str| {
                let _ = app.emit("nova-tool", serde_json::json!({ "name": name, "summary": summary }));
            };
            let confirm = |summary: &str, detail: &str| confirm_with_user(&app, summary, detail);
            let answer = companion::answer_with_mode(
                mode, &settings, action, &prompt, &context, &ground, image, &history, Some(&send), &agent::Hooks {
                    app: Some(&app),
                    on_tool: Some(&on_tool),
                    confirm: Some(&confirm),
                    background: false,
                },
            )?;
            if remember {
                if let Some(path) = &memory_path {
                    let _ = conversation::record(
                        path,
                        &action_name,
                        &memory_prompt,
                        &answer.text,
                        &answer.model,
                        answer.local,
                    );
                }
            }
            Ok::<_, String>((answer, false))
        }
    })
    .await
    .map_err(|e| format!("Nova couldn't finish: {e}"))??;
    reply.spoken = spoke;
    Ok(reply)
}

#[derive(Clone, Copy, Serialize)]
struct ConversationView {
    count: usize,
    last_at: Option<u64>,
    enabled: bool,
}

#[tauri::command]
fn conversation_status(app: AppHandle) -> Result<ConversationView, String> {
    // Read the saved switch directly: this runs after every reply, and it has no reason to
    // re-run voice detection or the rest of the settings pipeline.
    let enabled = settings_path(&app)
        .map(read_or_default::<llm::Settings>)
        .unwrap_or_default()
        .remember_chats;
    let status = conversation::status(&conversation_path(&app)?);
    Ok(ConversationView {
        count: status.count,
        last_at: status.last_at,
        enabled,
    })
}

#[tauri::command]
fn clear_conversation(app: AppHandle) -> Result<(), String> {
    conversation::clear(&conversation_path(&app)?)
}

/// Parks a confirmation on the shared map, tells the panel, and waits for the click. A panel that
/// never answers (closed window, ignored bubble) reads as a no after two minutes, never as a yes.
fn confirm_with_user(app: &AppHandle, summary: &str, detail: &str) -> bool {
    let id = format!(
        "ask-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or(0)
    );
    let (sender, answer) = std::sync::mpsc::channel();
    app.state::<PendingAsks>()
        .0
        .lock()
        .expect("the ask map never poisons")
        .insert(id.clone(), sender);
    let asked = app
        .emit("nova-ask", serde_json::json!({ "id": id, "summary": summary, "detail": detail }))
        .is_ok();
    let allowed = if asked {
        answer
            .recv_timeout(std::time::Duration::from_secs(120))
            .unwrap_or(false)
    } else {
        false
    };
    app.state::<PendingAsks>()
        .0
        .lock()
        .expect("the ask map never poisons")
        .remove(&id);
    allowed
}

#[tauri::command]
fn resolve_ask(app: AppHandle, id: String, allow: bool) -> Result<bool, String> {
    let sender = app
        .state::<PendingAsks>()
        .0
        .lock()
        .expect("the ask map never poisons")
        .remove(&id);
    Ok(sender.map(|sender| sender.send(allow).is_ok()).unwrap_or(false))
}

/// What a saved notes folder resolves to, for the Setup panel's Check button.
#[tauri::command]
fn brain_check(path: String) -> Result<Vec<String>, String> {
    match brain::resolve(&path)? {
        Some(brain) => Ok(brain::describe(&brain)),
        None => Ok(vec!["No notes folder is configured.".into()]),
    }
}

#[tauri::command]
fn list_reminders(app: AppHandle) -> Result<Vec<reminders::Reminder>, String> {
    Ok(reminders::list(&data_dir(&app)?))
}

/// The panel's own add: the user typed it, so a job needs no extra confirmation here.
#[tauri::command]
fn add_reminder(app: AppHandle, text: String, due: String, repeat: String, job: bool) -> Result<reminders::Reminder, String> {
    reminders::add(&data_dir(&app)?, &text, &due, &repeat, job)
}

#[tauri::command]
fn cancel_reminder(app: AppHandle, id: String) -> Result<(), String> {
    reminders::remove(&data_dir(&app)?, &id).map(|_| ())
}

#[tauri::command]
fn snooze_reminder(app: AppHandle, id: String, until: String) -> Result<reminders::Reminder, String> {
    reminders::snooze(&data_dir(&app)?, &id, &until)
}

#[tauri::command]
fn start_focus(minutes: u64, task: String) -> focus::Status {
    focus::start(minutes, &task)
}

#[tauri::command]
fn stop_focus() -> focus::Status {
    focus::stop();
    focus::status()
}

#[tauri::command]
fn focus_status() -> focus::Status {
    focus::status()
}

#[tauri::command]
fn list_skills(app: AppHandle) -> Result<Vec<skills::Skill>, String> {
    let settings = current_settings(&app);
    let brain = brain::resolve(&settings.second_brain).ok().flatten();
    Ok(skills::list(&data_dir(&app)?, brain.as_ref().map(|b| b.root.as_path())))
}

#[tauri::command]
fn delete_skill(app: AppHandle, slug: String) -> Result<(), String> {
    skills::delete(&data_dir(&app)?, &slug)
}

/// Nova's durable memories, as the same text the agent's recall returns.
#[tauri::command]
fn list_memories(app: AppHandle) -> Result<String, String> {
    match brain::resolve(&current_settings(&app).second_brain)? {
        Some(brain) => memory::recall_text(&brain, "", 12),
        None => Ok("Set a Second Brain folder to keep durable memories.".into()),
    }
}

fn brain_for(app: &AppHandle) -> Result<brain::Brain, String> {
    brain::resolve(&current_settings(app).second_brain)?
        .ok_or_else(|| "Set a Second Brain folder (Setup → Second brain) so Nova has somewhere to keep memories.".to_string())
}

/// The Memory page's cards: everything Nova keeps about the user, editable and deletable.
#[tauri::command]
fn memory_cards(app: AppHandle) -> Result<Vec<memory::Entry>, String> {
    memory::all(&brain_for(&app)?)
}

#[tauri::command]
fn memory_edit(app: AppHandle, id: String, title: Option<String>, details: Option<String>, status: Option<String>) -> Result<memory::Entry, String> {
    let status = status.map(|raw| memory::Status::parse(&raw)).transpose()?;
    memory::update(&brain_for(&app)?, &id, memory::Patch { title, details, status, tags: None, due: None })
}

#[tauri::command]
fn memory_forget(app: AppHandle, id: String) -> Result<(), String> {
    memory::forget(&brain_for(&app)?, &id)
}

/// A plain-text report for bug reports: versions, switches and what is installed. Keys are
/// replaced by "set"/"blank" and never written.
#[tauri::command]
fn save_diagnostics(app: AppHandle) -> Result<String, String> {
    let settings = current_settings(&app);
    let mut value = serde_json::to_value(&settings).map_err(|e| e.to_string())?;
    if let Some(map) = value.as_object_mut() {
        for (key, field) in map.iter_mut() {
            if key.contains("key") {
                *field = serde_json::json!(if field.as_str().is_some_and(|v| !v.is_empty()) { "set" } else { "blank" });
            }
        }
    }
    let data = data_dir(&app)?;
    let brain_lines = match brain::resolve(&settings.second_brain) {
        Ok(Some(brain)) => brain::describe(&brain).join("; "),
        Ok(None) => "not configured".into(),
        Err(error) => error,
    };
    let report = format!(
        "NovaStars diagnostics\nversion: {}\nos: {} {}\ntime: {}\nreminders: {}\nskills: {}\nfocus: {}\nsecond brain: {}\n\nsettings (keys redacted):\n{}\n",
        app.package_info().version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S %z"),
        reminders::list(&data).len(),
        skills::list(&data, None).len(),
        if focus::status().active { "on" } else { "off" },
        brain_lines,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    );
    let dir = app.path().download_dir().map_err(|e| e.to_string())?;
    let file = dir.join(format!("NovaStars-diagnostics-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&file, report).map_err(|e| e.to_string())?;
    Ok(file.display().to_string())
}

/// Where "Create a new one" puts the Second Brain: "<Name> OS" on the real Desktop (the shell's
/// own folder, so a OneDrive-redirected or localized Desktop still works).
#[tauri::command]
fn default_brain_path(app: AppHandle, name: String) -> Result<String, String> {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect::<String>().trim().to_string();
    let folder = if name.is_empty() { "Nova OS".to_string() } else { format!("{name} OS") };
    Ok(app.path().desktop_dir().map_err(|e| e.to_string())?.join(folder).display().to_string())
}

/// The tour's "getting to know you": saved as one durable note, which the user typed and sent.
#[tauri::command]
fn remember_about(app: AppHandle, text: String) -> Result<String, String> {
    let Some(brain) = brain::resolve(&current_settings(&app).second_brain)? else {
        return Err("Set up a Second Brain first so Nova has somewhere to keep this.".into());
    };
    let tags = vec!["profile".to_string()];
    memory::remember(&brain, memory::Kind::Note, "About the user", text.trim(), &tags, None).map(|entry| entry.id)
}

/// The routing choice, saved on its own so the panel's dropdown doesn't need a full Save.
#[tauri::command]
fn set_route(app: AppHandle, route: String) -> Result<(), String> {
    if !["ask", "auto", "reason"].contains(&route.as_str()) {
        return Err("Route must be ask, auto or reason.".into());
    }
    let path = settings_path(&app)?;
    let mut settings: llm::Settings = read_or_default(path.clone());
    settings.route = route;
    write_atomic(path, &settings)
}

#[tauri::command]
fn get_card(id: String) -> Option<cards::Card> {
    cards::get(&id)
}

#[tauri::command]
fn update_card(app: AppHandle, id: String, data: serde_json::Value) -> Result<(), String> {
    cards::update(&app, &id, data)
}

#[tauri::command]
fn close_card(app: AppHandle, id: String) {
    cards::close(&app, &id);
}

#[cfg(windows)]
#[tauri::command]
async fn save_card_image(app: AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || cards::save_image(&app, &id)).await.map_err(|e| e.to_string())?
}

/// The Abilities page's "Install": the user typed the link, so no extra confirmation.
#[tauri::command]
async fn install_skill_link(app: AppHandle, source: String) -> Result<String, String> {
    let data = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (name, description, steps) = skills::fetch_skill(&source, |url| links::fetch(url).map(|page| page.body))?;
        skills::save(&data, &name, &description, &steps)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What a finished recording became.
#[derive(Serialize)]
struct Taught {
    slug: String,
    name: String,
    description: String,
    steps: String,
    /// The plain recording, so the user can see what was captured.
    recorded: Vec<String>,
}

/// "Watch me do this once": start noting clicks and keys.
#[cfg(windows)]
#[tauri::command]
fn teach_start(app: AppHandle, title: String) -> Result<(), String> {
    teach::start(&title)?;
    let _ = app.emit("nova-teach", serde_json::json!({ "recording": true, "steps": 0 }));
    Ok(())
}

/// Stop watching and turn the recording into a skill (named by the model when one is reachable).
#[cfg(windows)]
#[tauri::command]
async fn teach_stop(app: AppHandle) -> Result<Taught, String> {
    let (title, steps) = teach::stop()?;
    let _ = app.emit("nova-teach", serde_json::json!({ "recording": false, "steps": 0 }));
    tauri::async_runtime::spawn_blocking(move || make_skill(&app, &title, &steps))
        .await
        .map_err(|e| e.to_string())?
}

/// The agent's `stop_watching`: the same skill-making, said back as one line.
#[cfg(windows)]
pub(crate) fn make_skill_for_tool(app: &AppHandle, title: &str, steps: &[teach::Step]) -> Result<String, String> {
    make_skill(app, title, steps).map(|taught| format!(
        "Learned it as the skill \"{}\" ({} steps recorded). From now on, when asked to {}, read it with use_skill and repeat it with the computer tool.",
        taught.name, taught.recorded.len(), taught.description.to_lowercase()))
}

#[cfg(windows)]
fn make_skill(app: &AppHandle, title: &str, steps: &[teach::Step]) -> Result<Taught, String> {
    if steps.is_empty() {
        return Err("Nova didn't see any clicks or typing to learn from.".into());
    }
    let recorded: Vec<String> = steps.iter().map(teach::Step::line).collect();
    let settings = current_settings(app);
    let written = companion::route_saved(&settings).ok().and_then(|routed| {
        let request = llm::build_request(&routed, "You turn a recording of someone using their computer into a short, reusable how-to.", &teach::skill_prompt(title, steps));
        llm::send(request).ok().and_then(|raw| llm::extract_content(&raw).ok()).and_then(|text| teach::parse_skill(&text))
    });
    // No model reachable: the plain recording is still a skill Nova can follow.
    let (name, description, body) = written.unwrap_or_else(|| (
        if title.trim().is_empty() { "Recorded steps".to_string() } else { title.trim().to_string() },
        "Repeat what the user showed Nova".to_string(),
        recorded.iter().enumerate().map(|(i, line)| format!("{}. {line}", i + 1)).collect::<Vec<_>>().join("\n"),
    ));
    let body = format!("{body}\n\nUse the computer tool for these steps, naming targets by their visible text, and check the screenshot after each batch.");
    let slug = skills::save(&data_dir(app)?, &name, &description, &body)?;
    Ok(Taught { slug, name, description, steps: body, recorded })
}

/// The receipts timeline, newest first.
#[cfg(windows)]
#[tauri::command]
fn receipts_list(app: AppHandle) -> Result<Vec<receipts::Receipt>, String> {
    let mut all = receipts::load(&data_dir(&app)?);
    all.reverse();
    Ok(all)
}

#[cfg(windows)]
#[tauri::command]
fn receipt_undo(app: AppHandle, id: u64) -> Result<String, String> {
    receipts::undo(&app, id)
}

#[tauri::command]
fn list_agents() -> Vec<agents::Run> {
    agents::list()
}

#[tauri::command]
fn control_agent(app: AppHandle, id: String, action: String) -> Result<(), String> {
    agents::control(&app, &id, &action)
}

#[tauri::command]
fn send_agent(app: AppHandle, title: String, task: String) -> Result<String, String> {
    agents::spawn(&app, &title, &task, "")
}

/// Starts (or reuses) a connection and lists its tools, for the Connections page.
#[tauri::command]
async fn test_connection(connection: mcp::Connection) -> Result<Vec<mcp::Tool>, String> {
    tauri::async_runtime::spawn_blocking(move || mcp::test(&connection)).await.map_err(|e| e.to_string())?
}

/// Browser sign-in for a remote server; the token is kept beside settings, not in them.
#[tauri::command]
async fn sign_in_connection(app: AppHandle, connection: mcp::Connection) -> Result<(), String> {
    mcp_oauth::set_dir(data_dir(&app)?);
    tauri::async_runtime::spawn_blocking(move || {
        if connection.url.trim().is_empty() {
            return Err("Sign-in is for servers with an http(s) URL.".to_string());
        }
        #[cfg(windows)]
        let open = |url: &str| desktop::open_url(url);
        #[cfg(not(windows))]
        let open = |_: &str| Err::<(), String>("Sign-in needs Windows.".into());
        mcp_oauth::authorize(&connection.name, connection.url.trim(), &open)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Adds or replaces one connection in settings.json. Reads the file as saved (not with the
/// environment overrides), so an env-provided key is never written to disk.
fn add_connection_setting(app: &AppHandle, connection: mcp::Connection) -> Result<(), String> {
    let path = settings_path(app)?;
    let mut settings: llm::Settings = read_or_default(path.clone());
    settings.connections.retain(|c| mcp::slug(&c.name) != mcp::slug(&connection.name));
    settings.connections.push(connection);
    write_atomic(path, &settings)?;
    let _ = app.emit("nova-settings-changed", ());
    Ok(())
}

#[tauri::command]
async fn run_sync(app: AppHandle) -> Result<String, String> {
    let settings = current_settings(&app);
    let data = data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || sync::run(&data, &settings.sync_folder, &settings.sync_passphrase))
        .await
        .map_err(|e| e.to_string())?
}

/// Nova is still talking: a streamed reply is being synthesized or the Windows voice is mid-sentence.
#[tauri::command]
fn is_speaking() -> bool {
    #[cfg(windows)]
    {
        tts::streaming_active() || desktop::SYSTEM_SPEAKING.load(std::sync::atomic::Ordering::Acquire)
    }
    #[cfg(not(windows))]
    false
}

/// One background clock for reminders, jobs and the focus block. Reminders fire within ~15 s;
/// the window in front is looked at on the same beat.
fn spawn_scheduler(app: AppHandle) {
    let mut tick: u64 = 0;
    let mut stuck = stuck::Tracker::default();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(15));
        tick += 1;
        #[cfg(windows)]
        if teach::recording() {
            if teach::overdue() {
                if let Ok((title, steps)) = teach::stop() {
                    let _ = app.emit("nova-teach", serde_json::json!({ "recording": false, "steps": 0 }));
                    let result = make_skill(&app, &title, &steps).map(|taught| taught.name);
                    let _ = app.emit("nova-taught", result.unwrap_or_else(|e| e));
                }
            } else {
                let _ = app.emit("nova-teach", serde_json::json!({ "recording": true, "steps": teach::count() }));
            }
        }
        // Notice when the user is stuck — once (see stuck.rs).
        #[cfg(windows)]
        if current_settings(&app).notice_stuck {
            if let Some(offer) = stuck::tick(&mut stuck) {
                let _ = app.emit("nova-stuck", &offer);
            }
        }
        #[cfg(not(windows))]
        let _ = &mut stuck;
        // Sync every two minutes when a folder and passphrase are set; a failure is reported once
        // per change of message, not every round.
        if tick % 8 == 1 {
            let settings = current_settings(&app);
            if !settings.sync_folder.trim().is_empty() && !settings.sync_passphrase.is_empty() {
                if let Ok(data) = data_dir(&app) {
                    let result = sync::run(&data, &settings.sync_folder, &settings.sync_passphrase);
                    let _ = app.emit("nova-sync", result.unwrap_or_else(|error| format!("Sync failed: {error}")));
                }
            }
        }
        if let Ok(data) = data_dir(&app) {
            for reminder in reminders::take_due(&data, chrono::Local::now()) {
                let _ = app.emit("nova-reminder", &reminder);
            }
            #[cfg(windows)]
            if let Some(card) = day::tick(&app, &data) {
                let _ = app.emit("nova-day", &card);
            }
        }
        #[cfg(windows)]
        if focus::status().active {
            let (front, title) = desktop::foreground();
            if let Some(event) = focus::tick(&front, &title, &current_settings(&app).focus_distractions) {
                let _ = app.emit("nova-focus", &event);
                let _ = app.emit("nova-focus-status", focus::status());
            }
        }
    });
}

/// Creates the starter notes folder (never overwriting) and reports what now exists.
#[tauri::command]
fn brain_create(path: String) -> Result<Vec<String>, String> {
    Ok(brain::describe(&brain::create(&path)?))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = builder
        .manage(PreviousForeground::default())
        .manage(screen::ScreenState::default())
        .manage(desktop::ClipboardHistory::default())
        .manage(desktop::Watching::default())
        .manage(desktop::Downloads::default())
        .manage(desktop::Attention(AtomicBool::new(false)));
    builder
        .manage(Arc::new(Mutex::new(Store::default())))
        .manage(Arc::new(AtomicBool::new(false)))
        .manage(PendingAsks::default())
        .on_window_event(|window, event| {
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            set_mode,
            set_paused,
            get_view,
            plan_task,
            add_task,
            edit_task,
            split_task_step,
            load_settings,
            live_state,
            save_settings,
            speech_enabled,
            set_speech,
            #[cfg(windows)]
            speak_reply,
            stop_speaking,
            provider_defaults,
            set_expanded,
            ask_companion,
            test_provider,
            resolve_ask,
            conversation_status,
            clear_conversation,
            brain_check,
            brain_create,
            list_reminders,
            add_reminder,
            cancel_reminder,
            snooze_reminder,
            start_focus,
            stop_focus,
            focus_status,
            list_skills,
            delete_skill,
            list_memories,
            memory_cards,
            memory_edit,
            memory_forget,
            save_diagnostics,
            default_brain_path,
            remember_about,
            set_route,
            get_card,
            update_card,
            close_card,
            #[cfg(windows)]
            save_card_image,
            list_agents,
            control_agent,
            #[cfg(windows)]
            teach_start,
            #[cfg(windows)]
            teach_stop,
            #[cfg(windows)]
            receipts_list,
            #[cfg(windows)]
            receipt_undo,
            send_agent,
            test_connection,
            sign_in_connection,
            run_sync,
            is_speaking,
            install_skill_link,
            wake::wake_check,
            #[cfg(windows)]
            screen::capture_screen,
            #[cfg(windows)]
            screen::copy_screen_text,
            #[cfg(windows)]
            screen::share_screen,
            #[cfg(windows)]
            window_capture::share_window,
            #[cfg(windows)]
            screen::watch_screen,
            #[cfg(windows)]
            screen::begin_snip,
            #[cfg(windows)]
            screen::finish_snip,
            #[cfg(windows)]
            screen::propose_mouse,
            #[cfg(windows)]
            screen::cancel_mouse,
            #[cfg(windows)]
            screen::perform_mouse,
            companion::decode_drop,
            links::read_link,
            voice::transcribe_voice,
            canary_install::download_canary,
            #[cfg(windows)]
            kokoro_install::download_kokoro,
            #[cfg(windows)]
            desktop::clipboard_history,
            #[cfg(windows)]
            desktop::clipboard_copy,
            #[cfg(windows)]
            desktop::search_text,
            #[cfg(windows)]
            desktop::replace_selection,
            #[cfg(windows)]
            speak_text,
            #[cfg(windows)]
            desktop::watch_process,
            #[cfg(windows)]
            desktop::watch_download
        ])
        .setup(|app| {
            if let Ok(dir) = app.path().app_data_dir() {
                mcp_oauth::set_dir(dir);
            }
            agents::restore(app.handle());
            #[cfg(windows)]
            for window in app.webview_windows().values() {
                screen::exclude(window);
            }
            // One invisible, click-through window per monitor: the drawing surface for the
            // agent's on-screen marks. Built here (not in tauri.conf.json) because the count
            // follows the monitors. They capture-exclude like every Nova window, so Nova never
            // screenshots its own annotations.
            #[cfg(windows)]
            {
                use tauri::WebviewUrl;
                for (index, rect) in screen::monitors().into_iter().take(4).enumerate() {
                    let label = format!("overlay-{index}");
                    if let Ok(overlay) = tauri::WebviewWindowBuilder::new(app, &label, WebviewUrl::default())
                        .title("Nova overlay")
                        .decorations(false)
                        .transparent(true)
                        .always_on_top(true)
                        .focused(false)
                        .focusable(false)
                        .skip_taskbar(true)
                        .resizable(false)
                        .shadow(false)
                        .visible(true)
                        .build()
                    {
                        screen::exclude(&overlay);
                        let _ = overlay.set_ignore_cursor_events(true);
                        // The rects from the monitor walk are physical pixels; Tauri's builder
                        // speaks logical ones, so the placement happens here, physical to physical.
                        let _ = overlay.set_position(tauri::PhysicalPosition::new(rect.left, rect.top));
                        let _ = overlay.set_size(tauri::PhysicalSize::new(
                            (rect.right - rect.left).max(1) as u32,
                            (rect.bottom - rect.top).max(1) as u32,
                        ));
                    }
                }
            }
            if let Some(ghost) = app.get_webview_window("ghost") {
                ghost.set_ignore_cursor_events(true)?;
            }
            // Restore movement preference and the in-progress step before the
            // UI asks for them.
            let saved = load_store(app.handle());
            {
                let shared = app.state::<SharedStore>();
                let mut store = shared.lock().unwrap();
                *store = saved;
            }

            // Start as the dot: the configured 340px window would otherwise
            // flash as an empty panel for a frame before the UI mounts.
            let _ = resize_window(app.handle(), false, DOT_H, DOT_W);

            let showhide =
                MenuItem::with_id(app, "showhide", "Show / Hide Nova", true, None::<&str>)?;
            let follow_item =
                CheckMenuItem::with_id(app, "follow", "Follow Cursor", true, true, None::<&str>)?;
            let pause_item =
                CheckMenuItem::with_id(app, "pause", "Pause Nudges", true, false, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&showhide, &follow_item, &pause_item, &sep, &quit])?;

            // Reflect restored preferences in the checkmarks.
            let saved_now = {
                let shared = app.state::<SharedStore>();
                let store = shared.lock().unwrap();
                store.clone()
            };
            follow_item.set_checked(saved_now.mode == Mode::Follow)?;
            pause_item.set_checked(saved_now.paused)?;

            let follow_for_menu = follow_item.clone();
            let pause_for_menu = pause_item.clone();

            TrayIconBuilder::with_id("nova-tray")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Nova")
                .menu(&menu)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "showhide" => {
                        if let Some(w) = app.get_webview_window("main") {
                            if w.is_visible().unwrap_or(false) {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                            }
                        }
                    }
                    "follow" => {
                        let new_follow = !follow_for_menu.is_checked().unwrap_or(true);
                        let _ = follow_for_menu.set_checked(new_follow);
                        {
                            let shared = app.state::<SharedStore>();
                            let mut store = shared.lock().unwrap();
                            store.mode = if new_follow { Mode::Follow } else { Mode::Pin };
                            if store.mode == Mode::Pin {
                                store.paused = false;
                                let _ = pause_for_menu.set_checked(false);
                            }
                        }
                        persist_current(app);
                        push_state(app);
                    }
                    "pause" => {
                        let new_paused = !pause_for_menu.is_checked().unwrap_or(false);
                        let _ = pause_for_menu.set_checked(new_paused);
                        {
                            let shared = app.state::<SharedStore>();
                            let mut store = shared.lock().unwrap();
                            store.paused = new_paused;
                        }
                        persist_current(app);
                        push_state(app);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            // A hand-edited bad chord keeps the defaults rather than stopping the app.
            let _ = shortcuts::apply(&current_settings(app.handle()).shortcuts);
            spawn_scheduler(app.handle().clone());
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(windows)]
                {
                    follow::spawn(window.clone(), app.state::<SharedStore>().inner().clone());
                    desktop::spawn(window);
                }
                #[cfg(not(windows))]
                let _ = window;
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
