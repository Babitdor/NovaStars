use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use windows::Win32::Foundation::{
    CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WAIT_OBJECT_0, WPARAM,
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
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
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
    let enabled = crate::voice::model_dir_valid(std::path::Path::new(settings.canary_model.trim()));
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
    let chord = crate::shortcuts::get().voice;
    if key.vkCode == u32::from(chord.key) {
        if matches!(event.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) && chord.mods_down() {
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

pub(crate) fn automation() -> windows::core::Result<IUIAutomation> {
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

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Selection {
    text: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

/// One line of a text range arrives as four doubles (left, top, width, height).
fn rect_from_parts(parts: &[f64]) -> Option<RECT> {
    if parts.len() < 4 || !parts[..4].iter().all(|part| part.is_finite()) {
        return None;
    }
    let rect = RECT {
        left: parts[0] as i32,
        top: parts[1] as i32,
        right: (parts[0] + parts[2]) as i32,
        bottom: (parts[1] + parts[3]) as i32,
    };
    usable(&rect).then_some(rect)
}

fn usable(rect: &RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

/// The range hugs the selected glyphs, but several providers report an empty array for it, so
/// the element's own rect (the whole field) is what still places the pill.
fn preferred_rect(range: Option<RECT>, element: RECT) -> Option<RECT> {
    range.filter(usable).or(usable(&element).then_some(element))
}

fn selection_rect(range: &IUIAutomationTextRange, element: &IUIAutomationElement) -> Option<RECT> {
    unsafe {
        let first = range
            .GetBoundingRectangles()
            .ok()
            .filter(|bounds| !bounds.is_null())
            .and_then(|bounds| {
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
                    rect_from_parts(&parts)
                })();
                let _ = SafeArrayDestroy(bounds);
                result
            });
        preferred_rect(first, element.CurrentBoundingRectangle().ok()?)
    }
}

fn selected(element: &IUIAutomationElement) -> Option<Selection> {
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
        let range = ranges.GetElement(0).ok()?;
        let text = range.GetText(4097).ok()?.to_string();
        if text.trim().is_empty() || text.len() > 4096 {
            return None;
        }
        let rect = selection_rect(&range, element)?;
        Some(Selection {
            text,
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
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

/// Caps the explicit text-snip OCR so a window dump cannot fill the prompt.
const MAX_SCREEN_TEXT: usize = 1_400;
const INSPECT_WIDTH: i32 = 560;
const INSPECT_HEIGHT: i32 = 180;

fn inspect(automation: &IUIAutomation, point: POINT) -> Result<Attachment, String> {
    // Password protection is the one thing the image alone cannot express: never capture a
    // protected field, even when the app exposes no other text.
    if let Ok(element) = unsafe { automation.ElementFromPoint(point) } {
        if unsafe { element.CurrentIsPassword() }
            .map_err(|e| e.to_string())?
            .as_bool()
        {
            return Err("Protected fields cannot be inspected.".into());
        }
    }
    // A multimodal model reads layout, focus, icons, and colour from the crop; OCR text beside it
    // was mostly a second, conflicting description of the same pixels. The marked crop is the
    // attachment now.
    let image = capture_at(point).and_then(|crop| screen_image(crop, point));
    let Some(image) = image else {
        return Err("No screen image at the pointer. Try again.".into());
    };
    Ok(Attachment {
        name: "Pointer image".into(),
        text: String::new(),
        image: Some(image),
    })
}

/// The small, window-clipped region attached as the pointer image. Clipping keeps the app
/// behind the window out when the pointer is near an edge.
fn capture_at(point: POINT) -> Option<crate::screen::Frame> {
    let monitor = crate::follow::work_area(point, false).rcMonitor;
    let area = window_rect_at(point)
        .map(|window| clip_rect(monitor, window))
        .unwrap_or(monitor);
    if area.right - area.left < 20 || area.bottom - area.top < 20 {
        return None;
    }
    let width = INSPECT_WIDTH.min(area.right - area.left).max(1);
    let height = INSPECT_HEIGHT.min(area.bottom - area.top).max(1);
    let x = (point.x - width / 2).clamp(area.left, (area.right - width).max(area.left));
    let y = (point.y - height / 2).clamp(area.top, (area.bottom - height).max(area.top));
    let pixels = crate::screen::capture_bgra(x, y, width, height, width, height).ok()?;
    Some(crate::screen::Frame {
        region: RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        },
        width,
        height,
        pixels,
    })
}

fn screen_image(crop: crate::screen::Frame, point: POINT) -> Option<crate::companion::Image> {
    let mut pixels = crop.pixels;
    mark_pointer(
        &mut pixels,
        crop.width,
        crop.height,
        (point.x - crop.region.left, point.y - crop.region.top),
    );
    crate::screen::Frame {
        region: crop.region,
        width: crop.width,
        height: crop.height,
        pixels,
    }
    .image()
    .ok()
}

/// A small teal crosshair around the exact point, with a gap at the centre so it never covers
/// the word being asked about.
fn mark_pointer(pixels: &mut [u8], width: i32, height: i32, (x, y): (i32, i32)) {
    for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for step in 6..=12 {
            let px = x + dx * step;
            let py = y + dy * step;
            if px < 0 || py < 0 || px >= width || py >= height {
                continue;
            }
            let index = ((py * width + px) * 4) as usize;
            if index + 4 <= pixels.len() {
                pixels[index..index + 4].copy_from_slice(&[196, 209, 86, 255]);
            }
        }
    }
}

/// The marked crop at a given point (the agent's `look_at_pointer`).
pub(crate) fn inspect_point(point: POINT) -> Result<Attachment, String> {
    let _com = Com::init().map_err(|error| format!("Couldn't start screen inspection: {error}"))?;
    let automation =
        automation().map_err(|error| format!("Couldn't start screen inspection: {error}"))?;
    inspect(&automation, point)
}

/// The program and title of the top-level window under a point (not necessarily the one in front).
pub(crate) fn foreground_at(point: POINT) -> (String, String) {
    let Some(window) = root_window_at(point) else {
        return (String::new(), String::new());
    };
    let mut title = [0u16; 512];
    let length = unsafe { GetWindowTextW(window, &mut title) }.max(0) as usize;
    let title = String::from_utf16_lossy(&title[..length.min(title.len())]);
    (process_name(window).unwrap_or_default(), title.trim().chars().take(120).collect())
}

/// The pointer path used by the Ctrl+Alt+A chord and voice context: initialize COM locally,
/// inspect the current cursor, and return the marked crop.
pub(crate) fn inspect_at_cursor() -> Result<Attachment, String> {
    let _com = Com::init().map_err(|error| format!("Couldn't start screen inspection: {error}"))?;
    let automation =
        automation().map_err(|error| format!("Couldn't start screen inspection: {error}"))?;
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(|error| error.to_string())?;
    inspect(&automation, point)
}

/// The root window under the pointer. Clipping the crop to it keeps the app behind Nova out of
/// the context when the pointer is near a window edge.
fn root_window_at(point: POINT) -> Option<HWND> {
    unsafe {
        let window = WindowFromPoint(point);
        if window.is_invalid() {
            return None;
        }
        let root = GetAncestor(window, GA_ROOT);
        Some(if root.is_invalid() { window } else { root })
    }
}

fn window_rect_at(point: POINT) -> Option<RECT> {
    let window = root_window_at(point)?;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(window, &mut rect) }.ok()?;
    usable(&rect).then_some(rect)
}

fn clip_rect(bounds: RECT, other: RECT) -> RECT {
    RECT {
        left: bounds.left.max(other.left),
        top: bounds.top.max(other.top),
        right: bounds.right.min(other.right),
        bottom: bounds.bottom.min(other.bottom),
    }
}

fn tidy_screen_text(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn capped_screen_text(text: &str) -> String {
    let text = tidy_screen_text(text);
    if text.chars().count() <= MAX_SCREEN_TEXT {
        return text;
    }
    let mut cut = text.chars().take(MAX_SCREEN_TEXT).collect::<String>();
    cut.push('…');
    cut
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

/// What Nova grounds an answer in: the app and window in front, then the local time. Empty when
/// Windows will not say — an elevated or title-less window is a fair reason to ground nothing,
/// and every caller treats "" as "no grounding".
pub fn live_state() -> String {
    let (app, title) = foreground();
    let mut parts: Vec<String> = [app, title].into_iter().filter(|part| !part.is_empty()).collect();
    parts.push(stamp(unsafe { GetLocalTime() }));
    // A window title can be a page of its own; one short line is all a prompt needs.
    parts.join(" · ").chars().take(200).collect()
}

/// The program name and trimmed title of the window in front; blank parts when Windows will
/// not say.
pub fn foreground() -> (String, String) {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return (String::new(), String::new());
        }
        let mut title = [0u16; 512];
        let length = GetWindowTextW(window, &mut title).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..length.min(title.len())]);
        (process_name(window).unwrap_or_default(), title.trim().to_string())
    }
}

/// The executable name behind a window. `None` for a protected or already-exiting process,
/// which is exactly when Windows refuses to name it.
fn process_name(window: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 512];
        let mut size = path.len() as u32;
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        named.ok()?;
        let path = String::from_utf16_lossy(&path[..(size as usize).min(path.len())]);
        path.rsplit(['\\', '/']).next().map(str::to_string)
    }
}

/// `Monday 9 March 2026, 14:05`. English and spelled out on purpose: the model reads it, and a
/// locale-shaped date would mean different things on two machines.
fn stamp(time: SYSTEMTIME) -> String {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let day = DAYS.get(time.wDayOfWeek as usize).copied().unwrap_or_default();
    let month = MONTHS
        .get((time.wMonth as usize).saturating_sub(1))
        .copied()
        .unwrap_or_default();
    format!(
        "{day} {} {month} {}, {:02}:{:02}",
        time.wDay, time.wYear, time.wHour, time.wMinute
    )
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
            selection: selected(&element).map(|selection| selection.text),
        })
    }
}

pub(crate) fn type_text(text: &str) -> Result<(), String> {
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

/// Types into the app that was in front before Nova took focus. The click on the permission
/// bubble moves focus to Nova, so the previous foreground window is brought back first and
/// verified — typing into the wrong window is worse than not typing at all.
pub(crate) fn type_into_previous(app: &AppHandle, text: &str) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
    let saved = app.state::<crate::PreviousForeground>().0.load(Ordering::Acquire);
    let target = HWND(saved as _);
    if saved == 0 || !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err("The app that was in front is gone, so nothing was typed.".into());
    }
    unsafe {
        if GetForegroundWindow().0 != target.0 {
            let _ = SetForegroundWindow(target);
            std::thread::sleep(Duration::from_millis(120));
        }
        if GetForegroundWindow().0 != target.0 {
            return Err(
                "Nova could not bring the other app back to the front, so nothing was typed.".into(),
            );
        }
    }
    type_text(text)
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
    let mut inspected_this_hold = false;
    let mut last_selection = None;
    let mut dismissed_selection = None;
    let mut last_selection_check = Instant::now();
    let mut last_pointer = POINT::default();
    let mut last_motion = Instant::now();
    let mut voice = false;
    let mut complete_down = false;
    let mut escape_down = false;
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
        let chord = crate::shortcuts::get().voice.held();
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

        let complete = visible && crate::shortcuts::get().generate.held();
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
                        "",
                        None,
                        Some(&emit),
                        &crate::agent::Hooks::none(),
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
                let _ = window.emit("nova-selection", Option::<Selection>::None);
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
                // The first successful look in an Alt hold becomes a description request. Later
                // points while Alt stays down only replace the attached crop, so moving around
                // does not fire a model call for every pixel.
                if !inspected_this_hold && result.is_ok() {
                    inspected_this_hold = true;
                    let _ = window.emit("nova-inspect-auto", result);
                } else {
                    let _ = window.emit("nova-inspect", result);
                }
            }
        } else if !down(VK_MENU) {
            last_inspect = None;
            inspected_this_hold = false;
        }
        let escape = down(VK_ESCAPE);
        if escape && !escape_down {
            match last_selection.take() {
                Some(selection) => {
                    dismissed_selection = Some(selection);
                    let _ = window.emit("nova-selection", Option::<Selection>::None);
                }
                // The answer bubble lives in the same window, which is never focusable, so Esc has
                // to be noticed here and forwarded or it only reaches the app behind Nova.
                None => {
                    // Esc also stops computer use between steps.
                    crate::computer::stop();
                    let _ = window.emit("nova-dismiss", ());
                }
            }
        }
        escape_down = escape;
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

/// Markdown read aloud is noise, so the punctuation the renderer would have eaten goes, and the
/// sentence stays short enough to listen to.
pub(crate) fn speech_text(text: &str) -> String {
    let plain: String = text
        .replace("```", " ")
        .chars()
        .filter(|character| !matches!(character, '*' | '`' | '#' | '>'))
        .collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut spoken: String = plain.chars().take(400).collect();
    if plain.chars().count() > 400 {
        spoken.push('…');
    }
    spoken
}

// SPF_ASYNC | SPF_PURGEBEFORESPEAK. Async is what lets the next reply interrupt the current one.
const SPEECH_FLAGS: u32 = 1 | 2;
/// {96749377-3391-11D2-9EE3-00C04F797396} is SpVoice. The crate ships the interface, not the coclass.
const CLSID_SP_VOICE: u128 = 0x96749377_3391_11d2_9ee3_00c04f797396;

/// SAPI's queue belongs to a single voice instance, so a fresh instance per reply would talk over
/// the previous one instead of cutting it off. One lazy thread owns the voice and purges before
/// each sentence.
/// Only success is cached: a voice that was unavailable once (none installed yet, a transient COM
/// error) has to be retried, not remembered as broken for the rest of the session.
static SPEAKER: std::sync::OnceLock<std::sync::mpsc::Sender<String>> = std::sync::OnceLock::new();
/// The Windows voice is mid-sentence. Polled by the voice thread, read by "keep listening" and
/// the wake word, which must not open the mic over Nova's own voice.
pub(crate) static SYSTEM_SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opt-in text to speech. A failure only ever costs the audio, never the reply.
pub(crate) fn speak(text: &str) -> Result<(), String> {
    let spoken = speech_text(text);
    if spoken.trim().is_empty() {
        return Ok(());
    }
    if let Some(queue) = SPEAKER.get() {
        if queue.send(spoken.clone()).is_ok() {
            return Ok(());
        }
    }
    let started = start_speaker()?;
    started
        .send(spoken)
        .map_err(|_| "The speech voice stopped.".to_string())?;
    let _ = SPEAKER.set(started);
    Ok(())
}

fn start_speaker() -> Result<std::sync::mpsc::Sender<String>, String> {
    let (ready, started) = std::sync::mpsc::channel::<Result<(), String>>();
    let (sender, queue) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let _com = match Com::init() {
            Ok(com) => com,
            Err(error) => {
                let _ = ready.send(Err(error.to_string()));
                return;
            }
        };
        let voice = unsafe {
            CoCreateInstance(
                &windows::core::GUID::from_u128(CLSID_SP_VOICE),
                None,
                CLSCTX_INPROC_SERVER,
            )
        };
        let voice: windows::Win32::Media::Speech::ISpVoice = match voice {
            Ok(voice) => voice,
            Err(error) => {
                let _ = ready.send(Err(format!(
                    "The Windows speech voice is unavailable: {error}"
                )));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        loop {
            let sentence = match queue.recv_timeout(std::time::Duration::from_millis(150)) {
                Ok(sentence) => sentence,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let mut status = windows::Win32::Media::Speech::SPVOICESTATUS::default();
                    let speaking = unsafe { voice.GetStatus(&mut status, std::ptr::null_mut()) }.is_ok()
                        && status.dwRunningState & 2 != 0; // SPRS_IS_SPEAKING
                    SYSTEM_SPEAKING.store(speaking, std::sync::atomic::Ordering::Release);
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            SYSTEM_SPEAKING.store(!sentence.is_empty(), std::sync::atomic::Ordering::Release);
            if sentence.is_empty() {
                // Purge: cancel everything the voice is saying or has queued.
                let _ = unsafe { voice.Speak(windows::core::PCWSTR::null(), 1 | 2, None) };
                continue;
            }
            let wide: Vec<u16> = sentence.encode_utf16().chain(std::iter::once(0)).collect();
            // SAPI copies the text for an async queue entry, so the buffer can go afterwards.
            let _ = unsafe { voice.Speak(windows::core::PCWSTR(wide.as_ptr()), SPEECH_FLAGS, None) };
        }
    });
    started
        .recv()
        .map_err(|_| "The speech thread stopped.".to_string())??;
    Ok(sender)
}

/// Purges whatever the Windows voice has queued. The sentinel is an empty string, which the
/// voice thread turns into a purge-only SAPI call: interrupt-on-listen needs the voice silent
/// the moment the microphone opens, not after it finishes the sentence it is on.
pub(crate) fn speak_cancel() {
    if let Some(queue) = SPEAKER.get() {
        let _ = queue.send(String::new());
    }
}

fn encode_query(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// A local shell action: nothing leaves the machine except the browser's own request.
/// The bubble's Replace. Nova's window is never focusable, so the source app still owns the caret
/// and the selection — which is what makes this land in the right place, and also why the live
/// selection is re-read first: if the user moved on, typing would land in a different app.
#[tauri::command]
pub async fn replace_selection(expected: String, text: String) -> Result<(), String> {
    if text.len() > companion::MAX_CONTEXT {
        return Err("That answer is too long to type out.".into());
    }
    if expected.trim().is_empty() {
        return Err("There is no selected text to replace.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _com = Com::init().map_err(|error| error.to_string())?;
        let uia = automation().map_err(|error| error.to_string())?;
        let live = unsafe { uia.GetFocusedElement() }
            .ok()
            .and_then(|element| selected(&element));
        if !still_selected(&expected, live.as_ref().map(|selection| selection.text.as_str())) {
            return Err("The selection changed, so Nova did not type. Copy the answer instead.".into());
        }
        type_text(&text)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Only type over the text the answer was written for; anything else means the user moved on.
fn still_selected(expected: &str, live: Option<&str>) -> bool {
    let expected = expected.trim();
    !expected.is_empty() && live.is_some_and(|live| live.trim() == expected)
}

#[tauri::command]
pub fn search_text(text: String) -> Result<(), String> {
    // Long highlighted text is prepared into a bounded query instead of refused: the smart
    // normalizer keeps the leading sentence(s) that fit, so the user never has to shorten by hand.
    let query = crate::web::normalize_query(&text).map_err(|_| "Select some text to search for.".to_string())?;
    open_url(&format!("https://duckduckgo.com/?q={}", encode_query(&query)))
}

/// Opens a link in the default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    let url: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            windows::core::PCWSTR(url.as_ptr()),
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err("Windows couldn't open the browser.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stamp_reads_as_english_and_keeps_leading_zeros() {
        let monday = SYSTEMTIME {
            wYear: 2026,
            wMonth: 3,
            wDayOfWeek: 1,
            wDay: 9,
            wHour: 14,
            wMinute: 5,
            ..Default::default()
        };
        assert_eq!(stamp(monday), "Monday 9 March 2026, 14:05");
        assert_eq!(
            stamp(SYSTEMTIME {
                wYear: 2026,
                wMonth: 12,
                wDayOfWeek: 4,
                wDay: 31,
                wHour: 0,
                wMinute: 0,
                ..Default::default()
            }),
            "Thursday 31 December 2026, 00:00"
        );
    }

    #[test]
    fn selection_rect_prefers_the_range_then_falls_back_to_the_element() {
        let element = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 40,
        };
        let range = rect_from_parts(&[30.0, 22.0, 60.0, 16.0]).unwrap();
        assert_eq!((range.left, range.right, range.bottom), (30, 90, 38));
        assert_eq!(preferred_rect(Some(range), element), Some(range));
        // Providers that report no rectangles at all still place the pill on the field.
        assert_eq!(preferred_rect(None, element), Some(element));
        assert_eq!(preferred_rect(Some(RECT::default()), element), Some(element));
        assert_eq!(preferred_rect(None, RECT::default()), None);
        assert!(rect_from_parts(&[f64::NAN, 0.0, 10.0, 10.0]).is_none());
        assert!(rect_from_parts(&[5.0, 5.0, 0.0, 10.0]).is_none());
    }

    #[test]
    fn replace_refuses_when_the_selection_moved_on() {
        assert!(still_selected("const total = 1;", Some("const total = 1;")));
        assert!(still_selected("  padded  ", Some("padded")));
        assert!(!still_selected("const total = 1;", Some("something else")));
        assert!(!still_selected("const total = 1;", None));
        assert!(!still_selected("", Some("")));
    }

    #[test]
    fn the_pointer_marker_marks_the_point_without_covering_it() {
        let (width, height) = (32, 32);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        mark_pointer(&mut pixels, width, height, (16, 16));
        let at = |x: i32, y: i32| {
            let index = ((y * width + x) * 4) as usize;
            &pixels[index..index + 4]
        };
        assert_eq!(at(16, 16), [0, 0, 0, 0], "the pointed word stays visible");
        assert_eq!(at(16 + 12, 16), [196, 209, 86, 255], "a tick marks the point");
        assert_eq!(at(16 - 12, 16), [196, 209, 86, 255]);
        assert_eq!(at(16, 16 + 12), [196, 209, 86, 255]);
        assert_eq!(at(16, 16 - 12), [196, 209, 86, 255]);
        // A pointer near the edge is clipped, never an out-of-bounds write.
        mark_pointer(&mut pixels, width, height, (1, 1));
        mark_pointer(&mut pixels, width, height, (-20, 40));
    }

    #[test]
    fn the_pointer_crop_encodes_as_a_png_with_the_marker() {
        let (width, height) = (32, 32);
        let frame = crate::screen::Frame {
            region: RECT { left: 100, top: 200, right: 132, bottom: 232 },
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
        };
        let image = screen_image(frame, POINT { x: 116, y: 216 }).expect("crop image");
        assert_eq!(image.mime, "image/png");
        assert!(!image.data.is_empty());
    }

    #[test]
    fn text_snip_ocr_is_tidied_and_capped() {
        let capped = capped_screen_text(&"word ".repeat(1_000));
        assert_eq!(capped.chars().count(), MAX_SCREEN_TEXT + 1);
        assert!(capped.ends_with('…'));
        assert_eq!(tidy_screen_text("  a   b \n\n c "), "a b\nc");
    }

    #[test]
    fn the_crop_is_clipped_to_the_window_under_the_pointer() {
        let clipped = clip_rect(
            RECT { left: 0, top: 0, right: 100, bottom: 100 },
            RECT { left: 20, top: 30, right: 200, bottom: 40 },
        );
        assert_eq!(
            (clipped.left, clipped.top, clipped.right, clipped.bottom),
            (20, 30, 100, 40)
        );
    }

    #[test]
    fn spoken_replies_drop_markdown_and_stay_short() {
        assert_eq!(speech_text("**fixed** with `npm i`"), "fixed with npm i");
        assert_eq!(speech_text("## Build\n\n> quoted   text"), "Build quoted text");
        assert_eq!(speech_text("```\nlet ok = true;\n```"), "let ok = true;");
        let long = speech_text(&"word ".repeat(200));
        assert_eq!(long.chars().count(), 401);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn search_queries_are_percent_encoded() {
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("x&y=z"), "x%26y%3Dz");
        assert_eq!(encode_query("café"), "caf%C3%A9");
        assert_eq!(encode_query("-._~"), "-._~");
        let long = "word ".repeat(400);
        assert!(encode_query(&long).len() < 3 * long.len());
    }
}
