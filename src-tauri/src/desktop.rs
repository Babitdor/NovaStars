use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use windows::Win32::Foundation::{
    CloseHandle, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
};

use crate::companion::{self, Action, Attachment};

pub type ClipboardHistory = Mutex<Vec<String>>;
pub type Watching = Mutex<Vec<u32>>;
pub type Downloads = Mutex<Vec<std::path::PathBuf>>;
pub struct Attention(pub AtomicBool);
static VOICE_ENABLED: AtomicBool = AtomicBool::new(false);
static VOICE_DOWN: AtomicBool = AtomicBool::new(false);
static VOICE_KEY: AtomicBool = AtomicBool::new(false);
static VOICE_HOOK: AtomicBool = AtomicBool::new(false);

static VOICE_CONFIGURED: AtomicBool = AtomicBool::new(false);

pub fn configure_voice(settings: &crate::llm::Settings) {
    let enabled = std::path::Path::new(settings.whisper_model.trim()).is_file();
    VOICE_CONFIGURED.store(enabled, Ordering::Release);
    if !enabled {
        return;
    }
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        std::thread::spawn(|| unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let Ok(mouse) = SetWindowsHookExW(WH_MOUSE_LL, Some(voice_mouse), module, 0) else {
                return;
            };
            // The talk chord is swallowed as well, so holding it never also reaches the app
            // being talked about. Missing this hook only costs the swallow, not the recording.
            let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(voice_keys), module, 0).ok();
            VOICE_HOOK.store(true, Ordering::Release);
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
            VOICE_HOOK.store(false, Ordering::Release);
            let _ = UnhookWindowsHookEx(mouse);
            if let Some(keys) = keys {
                let _ = UnhookWindowsHookEx(keys);
            }
        });
    });
}

unsafe extern "system" fn voice_mouse(code: i32, event: WPARAM, data: LPARAM) -> LRESULT {
    if code < 0 || !matches!(event.0 as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        return unsafe { CallNextHookEx(None, code, event, data) };
    }
    let mouse = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
    if mouse.mouseData >> 16 == u32::from(XBUTTON2) {
        if event.0 as u32 == WM_XBUTTONDOWN && VOICE_ENABLED.load(Ordering::Acquire) {
            VOICE_DOWN.store(true, Ordering::Release);
            return LRESULT(1);
        }
        if event.0 as u32 == WM_XBUTTONUP && VOICE_DOWN.swap(false, Ordering::AcqRel) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, event, data) }
}

// Hold Ctrl+Alt+V while Nova is open to talk. Both edges are swallowed, but only the
// release that follows a swallowed press, so a normal Ctrl+Alt+V elsewhere still lands.
unsafe extern "system" fn voice_keys(code: i32, event: WPARAM, data: LPARAM) -> LRESULT {
    if code < 0 || !VOICE_ENABLED.load(Ordering::Acquire) {
        return unsafe { CallNextHookEx(None, code, event, data) };
    }
    let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
    if key.vkCode == u32::from(VK_V.0) {
        if matches!(event.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) && down(VK_CONTROL) && down(VK_MENU)
        {
            VOICE_KEY.store(true, Ordering::Release);
            return LRESULT(1);
        }
        if matches!(event.0 as u32, WM_KEYUP | WM_SYSKEYUP)
            && VOICE_KEY.swap(false, Ordering::AcqRel)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, event, data) }
}

fn notify(app: &AppHandle, message: String) {
    app.state::<Attention>().0.store(true, Ordering::Release);
    let _ = app.emit("nova-process", message);
}

pub(crate) struct Com;
impl Com {
    pub(crate) fn init() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn automation() -> windows::core::Result<IUIAutomation> {
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
}

#[derive(PartialEq)]
pub(crate) struct NamedControl {
    id: Vec<i32>,
    pub name: String,
    pub role: &'static str,
    pub bounds: windows::Win32::Foundation::RECT,
}

fn describe_control(element: &IUIAutomationElement) -> Option<NamedControl> {
    unsafe {
        if !element.CurrentIsEnabled().ok()?.as_bool()
            || element.CurrentIsOffscreen().ok()?.as_bool()
            || element.CurrentIsPassword().ok()?.as_bool()
        {
            return None;
        }
        #[allow(non_upper_case_globals)] // These names come from the Windows SDK.
        let role = match element.CurrentControlType().ok()? {
            UIA_ButtonControlTypeId => "button",
            UIA_MenuItemControlTypeId => "menu item",
            UIA_TabItemControlTypeId => "tab",
            UIA_ListItemControlTypeId => "list item",
            UIA_CheckBoxControlTypeId => "checkbox",
            UIA_RadioButtonControlTypeId => "radio button",
            _ => return None,
        };
        let name = element.CurrentName().ok()?.to_string();
        if name.trim().is_empty() || name.len() > 160 {
            return None;
        }
        let bounds = element.CurrentBoundingRectangle().ok()?;
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return None;
        }
        let array = element.GetRuntimeId().ok()?;
        if array.is_null() {
            return None;
        }
        let id = (|| {
            let low = SafeArrayGetLBound(array, 1).ok()?;
            let high = SafeArrayGetUBound(array, 1).ok()?;
            if high < low || high - low > 32 {
                return None;
            }
            (low..=high)
                .map(|index| {
                    let mut value = 0i32;
                    SafeArrayGetElement(array, &index, std::ptr::from_mut(&mut value).cast())
                        .ok()?;
                    Some(value)
                })
                .collect::<Option<Vec<_>>>()
        })();
        let _ = SafeArrayDestroy(array);
        Some(NamedControl {
            id: id?,
            name,
            role,
            bounds,
        })
    }
}

pub(crate) fn named_control(window: isize, name: &str) -> Option<NamedControl> {
    let _com = Com::init().ok()?;
    let uia = automation().ok()?;
    use windows::core::Interface;
    unsafe {
        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(500);
            let _ = uia2.SetTransactionTimeout(500);
        }
        let root = uia.ElementFromHandle(HWND(window as _)).ok()?;
        let condition = uia.ControlViewCondition().ok()?;
        let elements = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        let len = elements.Length().ok()?;
        if len > 300 {
            return None;
        }
        let mut matches = (0..len).filter_map(|index| {
            let element = elements.GetElement(index).ok()?;
            let visible_name = element.CurrentName().ok()?.to_string();
            if visible_name.trim().to_lowercase() != name.to_lowercase() {
                return None;
            }
            describe_control(&element)
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
}

pub(crate) fn control_at(point: POINT, expected: &NamedControl) -> bool {
    let check = || {
        let _com = Com::init().ok()?;
        let uia = automation().ok()?;
        unsafe {
            let mut element = uia.ElementFromPoint(point).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            for _ in 0..6 {
                if describe_control(&element).as_ref() == Some(expected) {
                    return Some(true);
                }
                element = walker.GetParentElement(&element).ok()?;
            }
        }
        Some(false)
    };
    check() == Some(true)
}

fn selected(element: &IUIAutomationElement) -> Option<String> {
    unsafe {
        if element.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        if ranges.Length().ok()? != 1 {
            return None;
        }
        let text = ranges.GetElement(0).ok()?.GetText(4097).ok()?.to_string();
        (!text.trim().is_empty() && text.len() <= 4096).then_some(text)
    }
}

fn field_value(element: &IUIAutomationElement) -> Option<String> {
    unsafe {
        if element.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let value: IUIAutomationValuePattern =
            element.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
        if value.CurrentIsReadOnly().ok()?.as_bool() {
            return None;
        }
        let text = value.CurrentValue().ok()?.to_string();
        (text.len() <= 8192).then_some(text)
    }
}

fn inspect(automation: &IUIAutomation, point: POINT) -> Result<Attachment, String> {
    if let Ok(element) = unsafe { automation.ElementFromPoint(point) } {
        if unsafe { element.CurrentIsPassword() }
            .map_err(|e| e.to_string())?
            .as_bool()
        {
            return Err("Protected fields cannot be inspected.".into());
        }
    }
    let text = recognize_at(point).map_err(|e| format!("Screen OCR failed: {e}"))?;
    if text.trim().is_empty() {
        return Err("No readable text near the pointer.".into());
    }
    Ok(Attachment {
        name: "Screen text".into(),
        text,
        image: None,
    })
}

fn recognize_at(point: POINT) -> windows::core::Result<String> {
    let monitor = crate::follow::work_area(point, false).rcMonitor;
    let width = 600.min(monitor.right - monitor.left).max(1);
    let height = 200.min(monitor.bottom - monitor.top).max(1);
    let x = (point.x - width / 2).clamp(monitor.left, (monitor.right - width).max(monitor.left));
    let y = (point.y - height / 2).clamp(monitor.top, (monitor.bottom - height).max(monitor.top));
    ocr_bgra(
        &crate::screen::capture_bgra(x, y, width, height, width, height)?,
        width,
        height,
    )
}

pub(crate) fn ocr_bgra(bytes: &[u8], width: i32, height: i32) -> windows::core::Result<String> {
    let _com = Com::init()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        width,
        height,
    )?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    Ok(engine.RecognizeAsync(&bitmap)?.join()?.Text()?.to_string())
}

#[derive(Clone, PartialEq, Eq)]
struct Caret {
    foreground: isize,
    control: isize,
    position: (i32, i32),
    value: String,
    prefix: String,
    selection: Option<String>,
}

fn caret_range(element: &IUIAutomationElement) -> Option<(IUIAutomationTextRange, String)> {
    unsafe {
        let pattern: IUIAutomationTextPattern2 =
            element.GetCurrentPatternAs(UIA_TextPattern2Id).ok()?;
        let mut active = windows::core::BOOL(0);
        let range = pattern.GetCaretRange(&mut active).ok()?;
        if !active.as_bool() {
            return None;
        }
        let text = pattern.DocumentRange().ok()?;
        text.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &range,
            TextPatternRangeEndpoint_Start,
        )
        .ok()?;
        Some((range, text.GetText(8193).ok()?.to_string()))
    }
}

fn range_position(range: &IUIAutomationTextRange) -> Option<POINT> {
    unsafe {
        let range = range.Clone().ok()?;
        let moved = range
            .MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1)
            .ok()?;
        if moved == 0 {
            range
                .MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1)
                .ok()?;
        }
        let bounds = range.GetBoundingRectangles().ok()?;
        if bounds.is_null() {
            return None;
        }
        let result = (|| {
            let low = SafeArrayGetLBound(bounds, 1).ok()?;
            if SafeArrayGetUBound(bounds, 1).ok()? - low < 3 {
                return None;
            }
            let mut parts = [0.0f64; 4];
            for (index, part) in parts.iter_mut().enumerate() {
                SafeArrayGetElement(
                    bounds,
                    &(low + index as i32),
                    std::ptr::from_mut(part).cast(),
                )
                .ok()?;
            }
            if !parts.iter().all(|part| part.is_finite()) || parts[3] <= 0.0 {
                return None;
            }
            Some(POINT {
                x: (parts[0] + if moved == 0 { parts[2] } else { 0.0 }) as i32,
                y: (parts[1] + parts[3]) as i32,
            })
        })();
        let _ = SafeArrayDestroy(bounds);
        result
    }
}

fn caret(automation: &IUIAutomation) -> Option<Caret> {
    unsafe {
        let foreground = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(foreground, None);
        if thread == 0 {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &mut info).ok()?;
        let element = automation.GetFocusedElement().ok()?;
        let value = field_value(&element)?;
        let (range, prefix) = caret_range(&element)?;
        if prefix.len() > 8192 {
            return None;
        }
        let mut position = POINT {
            x: info.rcCaret.left,
            y: info.rcCaret.bottom,
        };
        if info.hwndCaret.is_invalid() || !ClientToScreen(info.hwndCaret, &mut position).as_bool() {
            position = range_position(&range)?;
        }
        Some(Caret {
            foreground: foreground.0 as isize,
            control: info.hwndFocus.0 as isize,
            position: (position.x, position.y),
            value,
            prefix,
            selection: selected(&element),
        })
    }
}

fn type_text(text: &str) -> Result<(), String> {
    let inputs: Vec<_> = text
        .encode_utf16()
        .flat_map(|unit| {
            [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: unit,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            })
        })
        .collect();
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err("Windows rejected text insertion.".into());
    }
    Ok(())
}

#[derive(Clone, Serialize)]
struct Ghost {
    x: i32,
    y: i32,
    text: String,
    ready: bool,
}

fn show_ghost(window: &WebviewWindow, ghost: Option<Ghost>) {
    let Some(overlay) = window.app_handle().get_webview_window("ghost") else {
        return;
    };
    if let Some(ghost) = &ghost {
        let point = POINT {
            x: ghost.x,
            y: ghost.y,
        };
        let area = crate::follow::work_area(point, false).rcWork;
        let size = overlay.outer_size().ok();
        let width = size.map_or(294, |s| s.width as i32);
        let height = size.map_or(66, |s| s.height as i32);
        let x = (point.x + 4).clamp(area.left, (area.right - width).max(area.left));
        let y = (point.y + 4).clamp(area.top, (area.bottom - height).max(area.top));
        let _ = overlay.set_position(tauri::PhysicalPosition::new(x, y));
        let _ = overlay.emit_to("ghost", "nova-ghost", ghost);
        let _ = overlay.show();
    } else {
        let _ = overlay.hide();
    }
}

pub fn spawn(window: WebviewWindow) {
    configure_voice(&crate::current_settings(window.app_handle()));
    std::thread::spawn(move || run(window));
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn run(window: WebviewWindow) {
    let Ok(_com) = Com::init() else {
        return;
    };
    let Ok(uia) = automation() else {
        return;
    };
    let Ok(own) = window.hwnd() else {
        return;
    };
    let own = HWND(own.0);
    let mut clipboard = arboard::Clipboard::new().ok();
    let mut seq = unsafe { GetClipboardSequenceNumber() };
    let mut last_inspect = None;
    let mut last_selection = None;
    let mut dismissed_selection = None;
    let mut last_selection_check = Instant::now();
    let mut last_pointer = POINT::default();
    let mut last_motion = Instant::now();
    let mut voice = false;
    let mut complete_down = false;
    let mut ghost: Option<(Caret, String, Instant)> = None;
    let (suggestion_tx, suggestion_rx) = std::sync::mpsc::channel();
    let ghost_busy = AtomicBool::new(false);
    loop {
        std::thread::sleep(Duration::from_millis(33));
        let now = Instant::now();
        let foreground = unsafe { GetForegroundWindow() };
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            continue;
        }
        if point.x != last_pointer.x || point.y != last_pointer.y {
            last_pointer = point;
            last_motion = now;
        }

        let stamp = unsafe { GetClipboardSequenceNumber() };
        if stamp != seq {
            if let Some(text) = clipboard
                .as_mut()
                .and_then(|clipboard| clipboard.get_text().ok())
            {
                if !text.trim().is_empty() && text.len() <= companion::MAX_CONTEXT {
                    if let Ok(mut history) = window.state::<ClipboardHistory>().lock() {
                        history.retain(|item| item != &text);
                        history.insert(0, text);
                        history.truncate(8);
                    }
                }
                seq = stamp;
            }
        }

        let visible = window.is_visible().unwrap_or(false);
        let voice_configured = VOICE_CONFIGURED.load(Ordering::Acquire);
        VOICE_ENABLED.store(visible && voice_configured, Ordering::Release);
        if !visible {
            // A button or key released while Nova was hidden never reaches either hook.
            VOICE_DOWN.store(false, Ordering::Release);
            VOICE_KEY.store(false, Ordering::Release);
        }
        let mouse_held = if VOICE_HOOK.load(Ordering::Acquire) {
            VOICE_DOWN.load(Ordering::Acquire)
        } else {
            down(VK_XBUTTON2)
        };
        // Polling the chord as well keeps push-to-talk working when the keyboard hook could
        // not be installed; the hook only adds the swallow.
        let chord = down(VK_CONTROL) && down(VK_MENU) && down(VK_V);
        let recording = visible
            && voice_configured
            && (mouse_held || chord || VOICE_KEY.load(Ordering::Acquire));
        if voice != recording {
            voice = recording;
            let _ = window.emit("nova-voice", voice);
            if voice && foreground != own {
                let window = window.clone();
                std::thread::spawn(move || {
                    if let Ok(_com) = Com::init() {
                        if let Ok(uia) = automation() {
                            let _ = window.emit("nova-voice-context", inspect(&uia, point));
                        }
                    }
                });
            }
        }

        if let Ok((target, result)) = suggestion_rx.try_recv() {
            ghost_busy.store(false, Ordering::Relaxed);
            match result {
                Ok(text)
                    if caret(&uia).as_ref() == Some(&target)
                        && unsafe {
                            RegisterHotKey(None, 71, MOD_NOREPEAT, u32::from(VK_TAB.0))
                        }
                        .is_ok() =>
                {
                    let (x, y) = target.position;
                    show_ghost(
                        &window,
                        Some(Ghost {
                            x,
                            y,
                            text: String::clone(&text),
                            ready: true,
                        }),
                    );
                    ghost = Some((target, text, now));
                }
                Err(error) => {
                    show_ghost(&window, None);
                    let _ = window.emit("nova-desktop-error", error);
                }
                _ => {
                    show_ghost(&window, None);
                }
            }
        }
        if let Some((target, text, since)) = &ghost {
            let mut msg = MSG::default();
            let accept =
                unsafe { PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool();
            let current = caret(&uia);
            let valid = current.as_ref() == Some(target);
            if accept
                || !valid
                || now.duration_since(*since) > Duration::from_secs(12)
                || down(VK_ESCAPE)
                || !visible
            {
                let _ = unsafe { UnregisterHotKey(None, 71) };
                if accept && valid {
                    if let Err(error) = type_text(text) {
                        let _ = window.emit("nova-desktop-error", error);
                    }
                }
                ghost = None;
                show_ghost(&window, None);
            }
        }

        let complete = visible && down(VK_CONTROL) && down(VK_MENU) && down(VK_G);
        if complete
            && !complete_down
            && foreground != own
            && ghost.is_none()
            && !ghost_busy.load(Ordering::Relaxed)
        {
            if let Some(target) = caret(&uia) {
                let settings = crate::current_settings(window.app_handle());
                let window = window.clone();
                let tx = suggestion_tx.clone();
                ghost_busy.store(true, Ordering::Relaxed);
                std::thread::spawn(move || {
                    let mut text = String::new();
                    let (x, y) = target.position;
                    let (prompt, context) = match &target.selection {
                        Some(selection) => {
                            ("Rewrite the selected text for clarity.", selection.as_str())
                        }
                        None => (
                            "Continue the unfinished text at the caret.",
                            target.prefix.as_str(),
                        ),
                    };
                    let preview = Mutex::new(String::new());
                    let emit = |chunk: &str| {
                        if let Ok(mut preview) = preview.lock() {
                            preview.push_str(chunk);
                            if unsafe { GetForegroundWindow() }.0 as isize == target.foreground {
                                show_ghost(
                                    &window,
                                    Some(Ghost {
                                        x,
                                        y,
                                        text: format!(
                                            "{}…",
                                            preview.chars().take(120).collect::<String>()
                                        ),
                                        ready: false,
                                    }),
                                );
                            }
                        }
                    };
                    let result = companion::answer_with(
                        &settings,
                        Action::Complete,
                        prompt,
                        context,
                        None,
                        Some(&emit),
                    )
                    .and_then(|reply| {
                        text.push_str(reply.text.trim_end());
                        if text.trim().is_empty()
                            || text.chars().count() > 250
                            || text.chars().any(char::is_control)
                        {
                            Err("Nova couldn't generate a short inline suggestion.".into())
                        } else {
                            Ok(text)
                        }
                    });
                    let _ = tx.send((target, result));
                });
            } else {
                let _ = window.emit(
                    "nova-desktop-error",
                    "Place the caret in a supported editable field.",
                );
            }
        }
        complete_down = complete;

        if !visible
            || foreground == own
            || crate::follow::fullscreen_on(
                foreground,
                crate::follow::work_area(point, false).rcMonitor,
            )
        {
            if last_selection.take().is_some() {
                let _ = window.emit("nova-selection", Option::<String>::None);
            }
            continue;
        }
        if down(VK_MENU)
            && !down(VK_CONTROL)
            && !down(VK_LBUTTON)
            && now.duration_since(last_motion) > Duration::from_millis(450)
        {
            if last_inspect != Some((point.x, point.y)) {
                last_inspect = Some((point.x, point.y));
                let result = inspect(&uia, point);
                let _ = window.emit("nova-inspect", result);
            }
        } else if !down(VK_MENU) {
            last_inspect = None;
        }
        if down(VK_ESCAPE) && last_selection.is_some() {
            dismissed_selection = last_selection.take();
            let _ = window.emit("nova-selection", Option::<String>::None);
        }
        if !down(VK_LBUTTON)
            && now.duration_since(last_selection_check) >= Duration::from_millis(300)
        {
            last_selection_check = now;
            let mut selection = unsafe { uia.GetFocusedElement() }
                .ok()
                .and_then(|element| selected(&element));
            if selection == dismissed_selection {
                selection = None;
            } else {
                dismissed_selection = None;
            }
            if selection != last_selection {
                let _ = window.emit("nova-selection", &selection);
                last_selection = selection;
            }
        }
    }
}

#[tauri::command]
pub fn clipboard_history(app: AppHandle) -> Vec<String> {
    app.state::<ClipboardHistory>()
        .lock()
        .map(|items| items.clone())
        .unwrap_or_default()
}

#[tauri::command]
pub fn clipboard_copy(text: String, format: String, pattern: String) -> Result<String, String> {
    if text.len() > companion::MAX_CONTEXT || pattern.len() > 512 {
        return Err("Clipboard text or pattern is too large.".into());
    }
    let text = match format.as_str() {
        "plain" => text,
        "json" => serde_json::to_string_pretty(
            &serde_json::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        "regex" => {
            let regex = regex::Regex::new(&pattern).map_err(|e| e.to_string())?;
            let result = regex
                .find_iter(&text)
                .map(|part| part.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if result.is_empty() {
                return Err("The pattern matched no text.".into());
            }
            result
        }
        _ => return Err("Unknown clipboard format.".into()),
    };
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(&text))
        .map_err(|e| e.to_string())?;
    Ok(text)
}

#[tauri::command]
pub fn watch_process(app: AppHandle, pid: u32) -> Result<(), String> {
    let state = app.state::<Watching>();
    let mut watched = state.lock().map_err(|e| e.to_string())?;
    if pid == 0 || watched.contains(&pid) || watched.len() >= 8 {
        return Err(
            "Choose a running PID that isn't already watched. Nova can watch up to eight.".into(),
        );
    }
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .map_err(|e| e.to_string())?;
    let raw = handle.0 as isize;
    watched.push(pid);
    drop(watched);
    std::thread::spawn(move || {
        let handle = windows::Win32::Foundation::HANDLE(raw as _);
        let result = unsafe {
            let mut code = 0;
            let result = if WaitForSingleObject(handle, u32::MAX) == WAIT_OBJECT_0
                && GetExitCodeProcess(handle, &mut code).is_ok()
            {
                format!("Process {pid} exited with code {code}.")
            } else {
                format!("Nova lost track of process {pid}.")
            };
            let _ = CloseHandle(handle);
            result
        };
        if let Ok(mut watched) = app.state::<Watching>().lock() {
            watched.retain(|item| *item != pid);
        }
        notify(&app, result);
    });
    Ok(())
}

#[tauri::command]
pub fn watch_download(app: AppHandle, temporary: String) -> Result<(), String> {
    use std::path::{Component, PathBuf, Prefix};
    let partial = PathBuf::from(temporary.trim());
    if !matches!(partial.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || !partial.is_absolute()
        || !matches!(
            partial.extension().and_then(|ext| ext.to_str()),
            Some("crdownload" | "part")
        )
    {
        return Err(
            "Enter the full path of an active .crdownload or .part file on a local drive.".into(),
        );
    }
    if !partial.is_file() {
        return Err("That partial download file is missing.".into());
    }
    let completed = partial.with_extension("");
    if completed.exists() {
        return Err("The final path already exists. Choose another active download.".into());
    }
    let state = app.state::<Downloads>();
    let mut downloads = state.lock().map_err(|error| error.to_string())?;
    if downloads.len() >= 8 || downloads.contains(&partial) {
        return Err("Choose a different download. Nova can watch up to eight at a time.".into());
    }
    downloads.push(partial.clone());
    drop(downloads);
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut missing_since = None;
        let result = loop {
            if start.elapsed() > Duration::from_secs(24 * 60 * 60) {
                break "Watch expired.";
            }
            if partial.is_file() {
                missing_since = None;
            } else if completed.is_file() {
                break "Download finished.";
            } else if missing_since.get_or_insert_with(Instant::now).elapsed()
                > Duration::from_secs(4)
            {
                break "Partial file disappeared before completion.";
            }
            std::thread::sleep(Duration::from_millis(750));
        };
        if let Ok(mut downloads) = app.state::<Downloads>().lock() {
            downloads.retain(|item| item != &partial);
        }
        notify(
            &app,
            format!(
                "{result} {}",
                completed.file_name().unwrap_or_default().to_string_lossy()
            ),
        );
    });
    Ok(())
}
