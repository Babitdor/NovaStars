use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

mod companion;
#[cfg(windows)]
mod desktop;
mod links;
mod llm;
mod motion;
#[cfg(windows)]
mod perception;
#[cfg(windows)]
mod screen;
mod tasks;
mod voice;
#[cfg(windows)]
mod window_capture;

#[cfg(windows)]
#[derive(Default)]
struct PreviousForeground(std::sync::atomic::AtomicIsize);

use tasks::{TaskState, TaskStep};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Follow,
    Pin,
}

/// Everything Nova persists between restarts: movement preference plus the
/// one revealed step. Model/API settings live separately in settings.json.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub mode: Mode,
    pub paused: bool,
    pub task: TaskState,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            mode: Mode::Follow,
            paused: false,
            task: TaskState::default(),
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
        GetAsyncKeyState, RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_LBUTTON, VK_SPACE,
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
        let hotkey = unsafe {
            RegisterHotKey(
                None,
                70,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                u32::from(VK_SPACE.0),
            )
        };
        if hotkey.is_err() {
            let _ = window.emit(
                "nova-desktop-error",
                "Ctrl+Alt+Space is already in use. Click Nova to open it.",
            );
        }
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
            let summon = hotkey.is_ok()
                && unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }
                    .as_bool();
            let foreground = unsafe { GetForegroundWindow() };
            if !foreground.is_invalid() && foreground != hwnd {
                previous.0.store(foreground.0 as isize, Ordering::Release);
            }
            if !window.is_visible().unwrap_or(false) && !summon {
                continue;
            }
            if summon {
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
            if summon {
                let mi = work_area(pt, false);
                let x = (pt.x + OFFSET_PX)
                    .clamp(mi.rcWork.left, (mi.rcWork.right - w).max(mi.rcWork.left));
                let y = (pt.y + OFFSET_PX)
                    .clamp(mi.rcWork.top, (mi.rcWork.bottom - h).max(mi.rcWork.top));
                let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
                let _ = window.set_focusable(true);
                let _ = window.set_focus();
                let _ = window.emit("nova-command", ());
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
const PANEL_W: f64 = 360.0;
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
    state_path(app).map(read_or_default).unwrap_or_default()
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

fn current_settings(app: &AppHandle) -> llm::Settings {
    let mut settings = settings_path(app)
        .map(read_or_default::<llm::Settings>)
        .unwrap_or_default()
        .with_env();
    // Blank whisper paths are filled from PATH and the usual install folders, so push-to-talk
    // works on a machine where whisper.cpp was installed the normal way.
    voice::resolve(&mut settings);
    settings
}

fn update_task(app: &AppHandle, f: impl FnOnce(&mut TaskState)) -> Result<TaskState, String> {
    let shared = app.state::<SharedStore>();
    let mut store = shared.lock().unwrap();
    f(&mut store.task);
    let task = store.task.clone();
    persist_store(app, &store)?;
    Ok(task)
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

/// Run a blocking provider call off the UI thread.
async fn run_llm(
    settings: llm::Settings,
    call: fn(&llm::Settings, &str) -> Result<Vec<String>, String>,
    input: String,
) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || call(&settings, &input))
        .await
        .map_err(|e| format!("Nova couldn't finish that: {e}"))?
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
    pub task: TaskState,
}

#[tauri::command]
fn get_view(app: AppHandle) -> View {
    let shared = app.state::<SharedStore>();
    let store = shared.lock().unwrap();
    View {
        mode: store.mode,
        paused: store.paused,
        task: store.task.clone(),
    }
}

/// Advisory only: asks the model for micro-steps. Nova never touches the
/// user's apps, input devices or windows.
#[tauri::command]
async fn decompose_task(app: AppHandle, goal: String) -> Result<Vec<TaskStep>, String> {
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Give Nova something to work with first.".to_string());
    }
    let texts = run_llm(current_settings(&app), llm::decompose, goal.clone()).await?;
    Ok(TaskState::from_texts(&goal, texts).steps)
}

#[tauri::command]
async fn start_task(app: AppHandle, goal: String) -> Result<TaskState, String> {
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Give Nova something to work with first.".to_string());
    }
    let texts = run_llm(current_settings(&app), llm::decompose, goal.clone()).await?;
    let task = TaskState::from_texts(&goal, texts);
    update_task(&app, move |t| *t = task)
}

#[tauri::command]
fn complete_current(app: AppHandle) -> Result<TaskState, String> {
    update_task(&app, |t| {
        t.complete_current();
    })
}

#[tauri::command]
async fn split_current(app: AppHandle) -> Result<TaskState, String> {
    let step = {
        let shared = app.state::<SharedStore>();
        let store = shared.lock().unwrap();
        store.task.current().map(|s| s.text.clone())
    }
    .ok_or_else(|| "Nothing to split right now.".to_string())?;
    let texts = run_llm(current_settings(&app), llm::split_step, step).await?;
    update_task(&app, move |t| {
        t.replace_current(texts);
    })
}

#[tauri::command]
fn load_settings(app: AppHandle) -> llm::Settings {
    current_settings(&app)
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
    companion::route(&settings, companion::Action::Ask)?;
    if !settings.whisper_model.trim().is_empty()
        && !std::path::Path::new(settings.whisper_model.trim()).is_file()
    {
        return Err("The Whisper model file is missing.".into());
    }
    write_atomic(settings_path(&app)?, &settings)?;
    #[cfg(windows)]
    {
        let mut spoken = settings.with_env();
        voice::resolve(&mut spoken);
        desktop::configure_voice(&spoken);
    }
    Ok(())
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
            None,
            Some(&delta),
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
    tauri::async_runtime::spawn_blocking(move || {
        let send = |text: &str| {
            let _ = chunks.send(text.to_owned());
        };
        companion::answer_with(&settings, action, &prompt, &context, image, Some(&send))
    })
    .await
    .map_err(|e| format!("Nova couldn't finish: {e}"))?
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
        .on_window_event(|window, event| {
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![
            set_mode,
            set_paused,
            get_view,
            decompose_task,
            start_task,
            complete_current,
            split_current,
            load_settings,
            save_settings,
            provider_defaults,
            set_expanded,
            ask_companion,
            test_provider,
            #[cfg(windows)]
            screen::capture_screen,
            #[cfg(windows)]
            screen::share_screen,
            #[cfg(windows)]
            window_capture::share_window,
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
            #[cfg(windows)]
            desktop::clipboard_history,
            #[cfg(windows)]
            desktop::clipboard_copy,
            #[cfg(windows)]
            desktop::watch_process,
            #[cfg(windows)]
            desktop::watch_download
        ])
        .setup(|app| {
            #[cfg(windows)]
            for window in app.webview_windows().values() {
                screen::exclude(window);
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
