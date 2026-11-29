use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use windows::{
    core::Interface,
    Graphics::{
        Capture::{
            Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCapturePicker,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        Imaging::SoftwareBitmap,
    },
    Storage::Streams::{Buffer, DataReader},
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION},
            Dxgi::IDXGIDevice,
        },
        System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice,
        UI::Shell::IInitializeWithWindow,
    },
};

#[tauri::command]
pub async fn share_window(app: AppHandle) -> Result<Option<String>, String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Nova's window is unavailable.")?;
    let owner = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
    let (send, receive) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let selection = (|| {
                let picker = GraphicsCapturePicker::new()?;
                unsafe {
                    picker
                        .cast::<IInitializeWithWindow>()?
                        .Initialize(HWND(owner as _))?;
                }
                picker.PickSingleItemAsync()
            })();
            let _ = send.send(selection);
        })
        .map_err(|error| error.to_string())?;
    let selected = tauri::async_runtime::spawn_blocking(move || {
        let _com = crate::desktop::Com::init().map_err(|error| error.to_string())?;
        let operation = receive
            .recv()
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        match operation.join() {
            Ok(item) => Ok(Some(item)),
            // A null WinRT result is surfaced as E_POINTER by the bindings.
            Err(error)
                if error.code() == windows::core::HRESULT(0x80004003_u32 as i32)
                    || error.code() == windows::core::HRESULT(0x800704C7_u32 as i32) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.to_string()),
        }
    })
    .await
    .map_err(|error| error.to_string())??;
    let Some(item) = selected else {
        return Ok(None);
    };
    let name = item
        .DisplayName()
        .map_err(|error| error.to_string())?
        .to_string();
    {
        let state = app.state::<crate::screen::ScreenState>();
        let mut state = state.lock().map_err(|error| error.to_string())?;
        // A window replaces the display region rather than sitting beside it.
        state.shared = None;
        state.shared_window = Some(item);
    }
    // Changing the source ends any watch that was following the old one.
    crate::screen::stop_watch(&app);
    Ok(Some(name))
}

pub fn snapshot(item: GraphicsCaptureItem) -> Result<(i32, i32, Vec<u8>), String> {
    let _com = crate::desktop::Com::init().map_err(|error| error.to_string())?;
    let capture = || -> windows::core::Result<(i32, i32, Vec<u8>)> {
        if !GraphicsCaptureSession::IsSupported()? {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005_u32 as i32),
                "Windows Graphics Capture is unavailable.",
            ));
        }
        let mut device = None;
        unsafe {
            let create = |driver, device: &mut _| {
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(device),
                    None,
                    None,
                )
            };
            if create(D3D_DRIVER_TYPE_HARDWARE, &mut device).is_err() {
                create(D3D_DRIVER_TYPE_WARP, &mut device)?;
            }
        }
        let device: IDXGIDevice = device
            .ok_or_else(|| {
                windows::core::Error::from_hresult(windows::core::HRESULT(0x80004003_u32 as i32))
            })?
            .cast()?;
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device)? }.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let frame = loop {
            if let Ok(frame) = pool.TryGetNextFrame() {
                break frame;
            }
            if Instant::now() >= deadline {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x800705B4_u32 as i32),
                    "The shared source returned no frame.",
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let size = frame.ContentSize()?;
        let bitmap = SoftwareBitmap::CreateCopyFromSurfaceAsync(&frame.Surface()?)?.join()?;
        let (width, height) = (bitmap.PixelWidth()?, bitmap.PixelHeight()?);
        if size.Width < 1
            || size.Height < 1
            || size.Width > width
            || size.Height > height
            || i64::from(width) * i64::from(height) > 32_000_000
        {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80070057_u32 as i32),
                "The capture size changed or exceeds the supported limit.",
            ));
        }
        let count = (width * height * 4) as u32;
        let buffer = Buffer::Create(count)?;
        buffer.SetLength(count)?;
        bitmap.CopyToBuffer(&buffer)?;
        let mut pixels = vec![0; count as usize];
        DataReader::FromBuffer(&buffer)?.ReadBytes(&mut pixels)?;
        let edge = size.Width.max(size.Height).max(1100);
        let out_width = (size.Width * 1100 / edge).max(1);
        let out_height = (size.Height * 1100 / edge).max(1);
        let mut cropped = Vec::with_capacity((out_width * out_height * 4) as usize);
        for y in 0..out_height {
            let row = y * size.Height / out_height;
            for x in 0..out_width {
                let offset = ((row * width + x * size.Width / out_width) * 4) as usize;
                cropped.extend_from_slice(&pixels[offset..offset + 4]);
            }
        }
        let _ = session.Close();
        let _ = pool.Close();
        Ok((out_width, out_height, cropped))
    };
    capture().map_err(|error| format!("Window capture failed: {error}"))
}
