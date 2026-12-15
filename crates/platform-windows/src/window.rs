//! Owner-thread Windows Graphics Capture. Only owned BGRA pixels leave the capture.
use std::{marker::PhantomData, rc::Rc, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{Capture::*, DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat}, SizeInt32},
    Win32::{Foundation::*, Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, IDXGIDevice}},
        System::{Threading::GetCurrentProcessId, WinRT::{*, Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop}},
        UI::WindowsAndMessaging::*},
    core::{BOOL, Error, Interface, Result, factory},
};
use crate::{CapturedVideo, desktop::{desktop_pixels, mapped_pixel_len}};

/// Transient selection identity; never persist or restore native handles.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowInfo {
    pub hwnd: usize,
    pub process_id: u32,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

fn eligible(visible: bool, top_level: bool, tool: bool, pid: u32, own_pid: u32, title: &str) -> bool {
    visible && top_level && !tool && pid != 0 && pid != own_pid && !title.trim().is_empty()
}

fn window_info(hwnd: HWND, include_own: bool) -> Option<WindowInfo> {
    // SAFETY: these functions only query an OS handle; races are revalidated before capture.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut title = vec![0u16; 1024];
        let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..len]);
        if !eligible(IsWindowVisible(hwnd).as_bool(), GetAncestor(hwnd, GA_ROOT) == hwnd,
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0,
            pid, if include_own { 0 } else { GetCurrentProcessId() }, &title) { return None; }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        Some(WindowInfo { hwnd: hwnd.0 as usize, process_id: pid, title,
            width: (rect.right - rect.left).max(0) as u32, height: (rect.bottom - rect.top).max(0) as u32 })
    }
}

pub fn capture_windows() -> Result<Vec<WindowInfo>> {
    unsafe extern "system" fn enumerate(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows synchronously supplies the unique live Vec pointer below.
        let windows = unsafe { &mut *(data.0 as *mut Vec<WindowInfo>) };
        if let Some(info) = window_info(hwnd, false) { windows.push(info); }
        TRUE
    }
    let mut windows = Vec::new();
    // SAFETY: callback has synchronous exclusive access to this stack-owned Vec.
    unsafe { EnumWindows(Some(enumerate), LPARAM(&mut windows as *mut _ as isize))?; }
    Ok(windows)
}

fn validate_target(info: &WindowInfo) -> Result<()> {
    let hwnd = HWND(info.hwnd as *mut _);
    let mut pid = 0;
    // SAFETY: querying an opaque handle does not dereference application memory.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if !IsWindow(Some(hwnd)).as_bool() || pid == 0 || pid != info.process_id {
            return Err(Error::new(E_FAIL, "Selected window closed or changed ownership"));
        }
        let mut affinity = 0;
        // Other processes may deny this query; WGC's own protected-content enforcement still applies.
        if GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok() && affinity != 0 {
            return Err(Error::new(E_ACCESSDENIED, "Selected window excludes capture"));
        }
    }
    Ok(())
}

fn copy_bounds(surface_w: u32, surface_h: u32, content_w: i32, content_h: i32) -> Result<(u32, u32)> {
    if !(1..=16384).contains(&content_w) || !(1..=16384).contains(&content_h)
        || surface_w == 0 || surface_h == 0 {
        return Err(Error::new(E_FAIL, "Selected window has invalid capture dimensions"));
    }
    Ok((surface_w.min(content_w as u32), surface_h.min(content_h as u32)))
}

struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        // SAFETY: each successful owner-thread initialization is balanced after all COM resources drop.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
        Ok(Self)
    }
}
impl Drop for Apartment { fn drop(&mut self) { unsafe { RoUninitialize(); } } }

struct Frame(Direct3D11CaptureFrame, bool);
impl Drop for Frame { fn drop(&mut self) { if !self.1 { let _ = self.0.Close(); } } }

/// !Send/!Sync: the apartment, immediate context and capture remain on their owner thread.
pub struct WindowCapture {
    session: Option<GraphicsCaptureSession>,
    pool: Option<Direct3D11CaptureFramePool>,
    item: GraphicsCaptureItem,
    frame_token: i64,
    closed_token: i64,
    ready: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    staging: Option<ID3D11Texture2D>,
    staging_size: (u32, u32),
    dimensions: (u32, u32),
    pool_size: SizeInt32,
    bridge: IDirect3DDevice,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    target: WindowInfo,
    _apartment: Apartment,
    _thread: PhantomData<Rc<()>>,
}

impl WindowCapture {
    pub fn new(info: &WindowInfo) -> Result<Self> {
        validate_target(info)?;
        let apartment = Apartment::new()?;
        if !GraphicsCaptureSession::IsSupported()? { return Err(Error::new(E_FAIL, "Windows Graphics Capture is unavailable")); }
        // SAFETY: validated HWND, owning apartment, and exclusively owned D3D device/context outputs.
        unsafe {
            let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(info.hwnd as *mut _))?;
            let size = item.Size()?;
            copy_bounds(size.Width as u32, size.Height as u32, size.Width, size.Height)?;
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
            let device = device.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let context = context.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let bridge: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&bridge, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            // Windows 10 2004 is the supported minimum; report unsupported cursor API explicitly.
            session.SetIsCursorCaptureEnabled(true)?;
            let ready = Arc::new(AtomicBool::new(false));
            let closed = Arc::new(AtomicBool::new(false));
            let flag = ready.clone();
            let frame_token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| { flag.store(true, Ordering::Release); Ok(()) }))?;
            let flag = closed.clone();
            let closed_token = match item.Closed(&TypedEventHandler::new(move |_, _| { flag.store(true, Ordering::Release); Ok(()) })) {
                Ok(token) => token,
                Err(error) => { let _ = pool.RemoveFrameArrived(frame_token); let _ = session.Close(); let _ = pool.Close(); return Err(error); }
            };
            let capture = Self { session: Some(session), pool: Some(pool), item, frame_token, closed_token, ready, closed,
                staging: None, staging_size: (0, 0), dimensions: (size.Width as u32, size.Height as u32), pool_size: size,
                bridge, context, device, target: info.clone(), _apartment: apartment, _thread: PhantomData };
            validate_target(info)?;
            capture.session.as_ref().unwrap().StartCapture()?;
            Ok(capture)
        }
    }

    pub fn dimensions(&self) -> (u32, u32) { self.dimensions }

    pub fn capture(&mut self) -> Result<Option<CapturedVideo>> {
        validate_target(&self.target)?;
        if self.closed.load(Ordering::Acquire) { return Err(Error::new(E_FAIL, "Selected window capture closed")); }
        // SAFETY: device belongs to this thread; removal is queried even when no new frame arrives.
        unsafe { self.device.GetDeviceRemovedReason()?; }
        if !self.ready.swap(false, Ordering::AcqRel) { return Ok(None); }
        let pool = self.pool.as_ref().unwrap().clone();
        let mut raw = std::ptr::null_mut();
        // SAFETY: call the ABI directly to distinguish successful null (no frame) from genuine failures.
        unsafe { (pool.vtable().TryGetNextFrame)(pool.as_raw(), &mut raw).ok()?; }
        if raw.is_null() { return Ok(None); }
        // SAFETY: successful ABI output transfers exactly one COM reference to this frame guard.
        let mut frame = Frame(unsafe { Direct3D11CaptureFrame::from_raw(raw) }, false);
        let size = frame.0.ContentSize()?;
        let pixels = self.read_frame(&frame.0, size)?;
        // WGC requires all acquired frame references released before Recreate.
        frame.0.Close()?;
        frame.1 = true;
        drop(frame);
        if size != self.pool_size {
            pool.Recreate(&self.bridge, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            self.pool_size = size;
        }
        validate_target(&self.target)?;
        if self.closed.load(Ordering::Acquire) { return Err(Error::new(E_FAIL, "Selected window capture closed")); }
        self.dimensions = (pixels.width, pixels.height);
        Ok(Some(pixels))
    }

    fn read_frame(&mut self, frame: &Direct3D11CaptureFrame, size: SizeInt32) -> Result<CapturedVideo> {
        // SAFETY: live WGC surface and device belong to this capture; no mapped pointer escapes.
        unsafe {
            let texture: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (w, h) = copy_bounds(desc.Width, desc.Height, size.Width, size.Height)?;
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM { return Err(Error::new(E_FAIL, "Window capture did not provide BGRA8 pixels")); }
            if self.staging_size != (w, h) {
                let desc = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1,
                    Format: desc.Format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..Default::default() };
                let mut staging = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
                self.staging = staging;
                self.staging_size = (w, h);
            }
            let staging = self.staging.as_ref().ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let bounds = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            self.context.CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, 0, Some(&bounds));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let result = (|| {
                let len = mapped_pixel_len(w, h, mapped.RowPitch as usize)?;
                if mapped.pData.is_null() { return Err(Error::from_hresult(E_FAIL)); }
                desktop_pixels(std::slice::from_raw_parts(mapped.pData.cast(), len), w, h, mapped.RowPitch as usize, DXGI_MODE_ROTATION_IDENTITY)
            })();
            self.context.Unmap(staging, 0);
            result
        }
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.closed_token);
        if let Some(pool) = self.pool.as_ref() { let _ = pool.RemoveFrameArrived(self.frame_token); }
        if let Some(session) = self.session.take() { let _ = session.Close(); }
        if let Some(pool) = self.pool.take() { let _ = pool.Close(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::{core::w, Win32::Graphics::Gdi::*};

    struct OwnedWindow(HWND);
    impl Drop for OwnedWindow {
        fn drop(&mut self) { if unsafe { IsWindow(Some(self.0)) }.as_bool() { let _ = unsafe { DestroyWindow(self.0) }; } }
    }

    fn pump() {
        let mut message = MSG::default();
        unsafe { while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        } }
    }

    unsafe extern "system" fn probe_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: the registered class delegates every message to the system default procedure.
        unsafe { DefWindowProcW(hwnd, message, wp, lp) }
    }

    fn wait_frame(capture: &mut WindowCapture, expected: Option<(u32, u32)>) -> Result<CapturedVideo> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            pump();
            if let Some(frame) = capture.capture()? {
                if expected.is_none_or(|size| size == (frame.width, frame.height)) { return Ok(frame); }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(Error::new(E_FAIL, "Owned window capture exceeded five-second frame bound"))
    }

    #[test]
    fn invalid_or_reused_handle_never_starts_capture() {
        let info = WindowInfo { hwnd: 0, process_id: 42, title: String::new(), width: 32, height: 32 };
        assert!(WindowCapture::new(&info).is_err());
        // A live own HWND with the wrong PID must fail before WinRT activation.
        let window = OwnedWindow(unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), w!("Owned identity test"),
            WS_POPUP, 0, 0, 32, 32, None, None, None, None).unwrap() });
        let mut stale = info;
        stale.hwnd = window.0.0 as usize;
        assert!(WindowCapture::new(&stale).is_err());
    }

    #[test]
    #[ignore = "Creates only controlled test windows and verifies actual WGC pixels; requires interactive Windows desktop"]
    fn owned_window_native_pixels_resize_occlusion_and_close() -> Result<()> {
        unsafe {
            struct Brush(HBRUSH);
            impl Drop for Brush { fn drop(&mut self) { let _ = unsafe { DeleteObject(self.0.into()) }; } }
            let brush = Brush(CreateSolidBrush(COLORREF(0x003366cc)));
            let class = w!("MiduliveOwnedWgcProbe");
            let registered = RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(probe_proc),
                hbrBackground: brush.0, lpszClassName: class, ..Default::default() });
            if registered == 0 { return Err(Error::from_thread()); }
            struct Class(windows::core::PCWSTR);
            impl Drop for Class { fn drop(&mut self) { let _ = unsafe { UnregisterClassW(self.0, None) }; } }
            let _class = Class(class);
            let target = OwnedWindow(CreateWindowExW(WINDOW_EX_STYLE::default(), class, w!("Midulive owned capture probe"),
                WS_POPUP | WS_VISIBLE, 80, 80, 160, 120, None, None, None, None)?);
            pump();
            let info = window_info(target.0, true).ok_or_else(|| Error::from_hresult(E_FAIL))?;
            assert!(!capture_windows()?.iter().any(|entry| entry.hwnd == info.hwnd));
            let mut capture = WindowCapture::new(&info)?;
            let first = wait_frame(&mut capture, Some((160, 120)))?;
            let center = ((first.height / 2) as usize * first.stride) + first.width as usize / 2 * 4;
            let pixel = &first.bgra[center..center + 4];
            assert_eq!(pixel, &[51, 102, 204, 255]);
            println!("owned WGC initial={}x{} BGRA={pixel:?}", first.width, first.height);
            // Opaque white test window fully covers the target; capture must retain target pixels.
            let cover = OwnedWindow(CreateWindowExW(WS_EX_TOPMOST, w!("STATIC"), w!("Midulive owned occluder"),
                WS_POPUP | WS_VISIBLE | WINDOW_STYLE(6), 80, 80, 160, 120, None, None, None, None)?);
            pump();
            SetWindowPos(target.0, None, 300, 200, 192, 128, SWP_NOZORDER | SWP_NOACTIVATE)?;
            // Keep the opaque cover over the moved/resized target as well.
            SetWindowPos(cover.0, Some(HWND_TOPMOST), 300, 200, 192, 128, SWP_NOACTIVATE)?;
            let resized = wait_frame(&mut capture, Some((192, 128)))?;
            let center = resized.height as usize / 2 * resized.stride + resized.width as usize / 2 * 4;
            assert_eq!(&resized.bgra[center..center + 4], &[51, 102, 204, 255]);
            println!("owned WGC moved/occluded/resized={}x{} BGRA={:?}", resized.width, resized.height, &resized.bgra[center..center+4]);
            DestroyWindow(target.0)?;
            let stop = Instant::now();
            assert!(capture.capture().is_err());
            drop(capture);
            assert!(!IsWindow(Some(target.0)).as_bool());
            println!("owned WGC close rejected and capture released in {:?}", stop.elapsed());
        }
        Ok(())
    }

    #[test]
    fn selection_requires_a_live_matching_external_target() {
        assert!(eligible(true, true, false, 2, 1, "Target"));
        assert!(!eligible(false, true, false, 2, 1, "Target"));
        assert!(!eligible(true, false, false, 2, 1, "Target"));
        assert!(!eligible(true, true, true, 2, 1, "Target"));
        assert!(!eligible(true, true, false, 1, 1, "Target"));
        assert!(!eligible(true, true, false, 2, 1, "  "));
    }

    #[test]
    fn content_bounds_never_expose_pixels_outside_the_surface() {
        assert_eq!(copy_bounds(640, 480, 600, 400).unwrap(), (600, 400));
        assert_eq!(copy_bounds(640, 480, 800, 600).unwrap(), (640, 480));
        for (w, h) in [(0, 480), (-1, 480), (640, 0), (16385, 480)] {
            assert!(copy_bounds(640, 480, w, h).is_err());
        }
    }
}
