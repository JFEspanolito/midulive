//! Safe Windows startup and GPU preview infrastructure. No streaming engine yet.
#![cfg(target_os = "windows")]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod private_file;
mod camera;
mod window;
pub use camera::{CameraCapture, CameraInfo, available_cameras};
pub use window::{WindowCapture, WindowInfo, capture_windows};

use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::{marker::PhantomData, rc::Rc, sync::Arc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE, HWND},
        Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::*,
    },
    core::{Error, Interface, PWSTR, Result, w},
};

/// Ordered OS language preferences, with an empty list on OS failure.
pub fn preferred_languages() -> Vec<String> {
    let (mut count, mut length) = (0, 0);
    // SAFETY: the size query has valid writable counters and no output buffer.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length) }
        .is_err()
        || length == 0
    {
        return Vec::new();
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: the writable UTF-16 buffer has the requested capacity; the API receives that capacity.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    buffer
        .split(|&unit| unit == 0)
        .filter(|code| !code.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

struct ChildWindow(HWND);

impl Drop for ChildWindow {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the child window, is UI-thread-bound, and never exposes ownership.
        // The parent may already have destroyed its child; failure is harmless during cleanup.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

mod frames;
use frames::FramePool;
pub use frames::{AdapterInfo, FramePoolStats, GpuFrame};
mod metrics;
pub use metrics::PerformanceSnapshot;
mod audio;
pub use audio::{
    AAC_AUDIO_SPECIFIC_CONFIG, AUDIO_SAMPLE_RATE, AacEncoder, EncodedAudio, WasapiCapture,
};
pub use audio::{AudioDeviceInfo, CapturedAudio, audio_clock_ns, audio_devices};
mod desktop;
mod gpu_processor;
mod mp4;
mod text;
mod video;
pub use desktop::{CapturedVideo, DesktopCapture, DisplayInfo, GpuBgraFrame, desktop_displays};
pub use gpu_processor::{GpuNv12Frame, GpuVideoProcessor};
pub use mp4::Mp4Writer;
pub use text::{TextRasterizer, TextStyle};
pub use video::{
    EncodedVideo, VideoCodecKind, VideoEncoder, VideoEncoderInfo, available_encoders_for,
    available_video_encoders,
};

struct Gpu {
    back_buffer: Option<ID3D11Texture2D>,
    pool: FramePool,
    identity: Arc<()>,
    swap_chain: IDXGISwapChain,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    dimensions: (u32, u32),
}

impl Gpu {
    fn new(window: HWND) -> Result<Self> {
        let descriptor = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: 1,
                Height: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: window,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let (mut device, mut context, mut swap_chain) = (None, None, None);
        // SAFETY: window is a live owned HWND; descriptors and output slots remain valid for the call.
        // Hardware-only creation deliberately reports failure instead of claiming a CPU fallback is GPU.
        unsafe {
            D3D11CreateDeviceAndSwapChain(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&descriptor),
                Some(&mut swap_chain),
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        Ok(Self {
            back_buffer: None,
            pool: FramePool::default(),
            identity: Arc::new(()),
            swap_chain: swap_chain.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            context: context.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            device: device.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            dimensions: (0, 0),
        })
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if self.dimensions == (width, height) && self.back_buffer.is_some() {
            return Ok(());
        }
        // Drop every back-buffer reference before resizing the swap chain.
        self.back_buffer = None;
        self.dimensions = (0, 0);
        // SAFETY: no back-buffer views or bindings escape this owner. Sizes were validated by the caller.
        unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        // SAFETY: buffer zero exists and remains exclusively owned by this swap-chain wrapper.
        self.back_buffer = Some(unsafe { self.swap_chain.GetBuffer::<ID3D11Texture2D>(0)? });
        self.dimensions = (width, height);
        Ok(())
    }

    fn present(&self, frame: &GpuFrame) -> Result<bool> {
        let back_buffer = self
            .back_buffer
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        // SAFETY: resources were checked for device identity, size and format by the caller.
        // All writes/copies are submitted to this UI-owned immediate context in order.
        unsafe {
            self.context
                .CopyResource(back_buffer, &frame.resource.texture);
            let status = self.swap_chain.Present(1, DXGI_PRESENT(0));
            status.ok()?;
            Ok(status == windows::core::HRESULT(0))
        }
    }
}

/// A hardware-backed child preview, tied to the creating UI thread (not Send/Sync).
/// GPU resources are dropped before the child HWND. Parent destruction is tolerated.
pub struct GpuPreview {
    gpu: Gpu,
    child: ChildWindow,
    _ui_thread: PhantomData<Rc<()>>,
}

impl GpuPreview {
    pub fn adapter_name(&self) -> Result<String> {
        let dxgi: IDXGIDevice = self.gpu.device.cast()?;
        // SAFETY: the live device owns this adapter; the name is an inline UTF-16 array.
        let description = unsafe { dxgi.GetAdapter()?.GetDesc()? };
        let length = description
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(description.Description.len());
        Ok(String::from_utf16_lossy(&description.Description[..length]))
    }

    pub fn adapter_info(&self) -> Result<AdapterInfo> {
        let dxgi: IDXGIDevice = self.gpu.device.cast()?;
        // SAFETY: read-only queries against the live device on its creating thread.
        let (description, feature_level, format_support) = unsafe {
            (
                dxgi.GetAdapter()?.GetDesc()?,
                self.gpu.device.GetFeatureLevel(),
                self.gpu
                    .device
                    .CheckFormatSupport(DXGI_FORMAT_B8G8R8A8_UNORM)?,
            )
        };
        let length = description
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(description.Description.len());
        Ok(AdapterInfo {
            name: String::from_utf16_lossy(&description.Description[..length]),
            luid: ((description.AdapterLuid.HighPart as u64) << 32)
                | description.AdapterLuid.LowPart as u64,
            dedicated_video_memory_bytes: description.DedicatedVideoMemory,
            dedicated_system_memory_bytes: description.DedicatedSystemMemory,
            shared_system_memory_bytes: description.SharedSystemMemory,
            feature_level: feature_level.0 as u32,
            bgra8_texture2d: format_support & D3D11_FORMAT_SUPPORT_TEXTURE2D.0 as u32 != 0,
            bgra8_render_target: format_support & D3D11_FORMAT_SUPPORT_RENDER_TARGET.0 as u32 != 0,
        })
    }

    pub fn attach(parent: WindowHandle<'_>) -> Result<Self> {
        let RawWindowHandle::Win32(handle) = parent.as_raw() else {
            return Err(Error::from_hresult(E_INVALIDARG));
        };
        let parent = HWND(handle.hwnd.get() as *mut _);
        // SAFETY: OS handle validation does not dereference application memory. No cross-thread HWND use.
        if unsafe {
            !IsWindow(Some(parent)).as_bool()
                || GetWindowThreadProcessId(parent, None) != GetCurrentThreadId()
        } {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // SAFETY: STATIC is a system class; the parent is live on this thread. No user pointer is supplied.
        let child = ChildWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Midulive GPU preview"),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(parent),
                None,
                None,
                None,
            )?
        });
        let gpu = Gpu::new(child.0)?;
        Ok(Self {
            gpu,
            child,
            _ui_thread: PhantomData,
        })
    }

    /// Position in physical pixels. Zero-sized/minimized viewports perform no work.
    pub fn draw(&mut self, x: i32, y: i32, width: u32, height: u32, color: [f32; 4]) -> Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        if width > 16384
            || height > 16384
            || color
                .iter()
                .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if let Some(frame) = self.render_frame(width, height, color, 0)? {
            self.present_frame(x, y, &frame)?;
        }
        Ok(())
    }

    /// Render into the three-slot pool. Exhaustion and zero sizes return immediately.
    pub fn render_frame(
        &mut self,
        width: u32,
        height: u32,
        color: [f32; 4],
        pts_ns: u64,
    ) -> Result<Option<GpuFrame>> {
        if width == 0 || height == 0 {
            return Ok(None);
        }
        if width > 16384
            || height > 16384
            || color
                .iter()
                .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        self.gpu.pool.render(
            &self.gpu.device,
            &self.gpu.context,
            &self.gpu.identity,
            width,
            height,
            color,
            pts_ns,
        )
    }

    /// Optional read-only process and adapter measurements. Failures remain unknown.
    pub fn performance_snapshot(&self) -> PerformanceSnapshot {
        metrics::snapshot(&self.gpu.device)
    }

    /// Allocation and rendering counters for this preview's complete lifetime.
    pub fn frame_pool_stats(&self) -> FramePoolStats {
        self.gpu.pool.stats()
    }

    /// Present only frames created by this preview. No foreign-device copy is submitted.
    pub fn present_frame(&mut self, x: i32, y: i32, frame: &GpuFrame) -> Result<bool> {
        self.present_frame_in_rect(x, y, frame.width(), frame.height(), frame)
    }

    /// Fit the frame to a display rectangle while retaining its source-size GPU buffers.
    /// DXGI scales the swap-chain output to the child window; no CPU pixels are involved.
    pub fn present_frame_in_rect(
        &mut self,
        x: i32,
        y: i32,
        display_width: u32,
        display_height: u32,
        frame: &GpuFrame,
    ) -> Result<bool> {
        if display_width > 16384 || display_height > 16384 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if !Arc::ptr_eq(&self.gpu.identity, &frame.resource.device_identity) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if display_width == 0 || display_height == 0 {
            return Ok(false);
        }
        // SAFETY: UI ownership guarantees live HWND access and dimensions fit i32.
        unsafe {
            SetWindowPos(
                self.child.0,
                None,
                x,
                y,
                display_width as i32,
                display_height as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )?;
        }
        self.gpu.resize(frame.width(), frame.height())?;
        self.gpu.present(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::Win32WindowHandle;
    use std::num::NonZeroIsize;

    fn test_parent() -> Result<ChildWindow> {
        // SAFETY: creates an owned test window using a built-in class and no user pointers.
        Ok(ChildWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Frame pool test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                128,
                128,
                None,
                None,
                None,
                None,
            )?
        }))
    }

    fn test_preview(parent: &ChildWindow) -> Result<GpuPreview> {
        let raw = Win32WindowHandle::new(NonZeroIsize::new(parent.0.0 as isize).unwrap());
        // SAFETY: the test owner keeps the parent live until the preview is dropped.
        GpuPreview::attach(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) })
    }

    fn read_pixel(preview: &GpuPreview, frame: &GpuFrame) -> Result<[u8; 4]> {
        let descriptor = D3D11_TEXTURE2D_DESC {
            Width: frame.width(),
            Height: frame.height(),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: test-only CPU readback on the owning context, with matching resource layout.
        unsafe {
            preview
                .gpu
                .device
                .CreateTexture2D(&descriptor, None, Some(&mut staging))?;
            let staging = staging.unwrap();
            preview
                .gpu
                .context
                .CopyResource(&staging, &frame.resource.texture);
            preview
                .gpu
                .context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pixel = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), 4)
                .try_into()
                .unwrap();
            preview.gpu.context.Unmap(&staging, 0);
            Ok(pixel)
        }
    }

    #[test]
    fn snapshots_and_pool_counters_measure_real_work_without_growth() -> Result<()> {
        let parent = test_parent()?;
        let mut preview = test_preview(&parent)?;
        assert_eq!(preview.frame_pool_stats().texture_allocations, 0);
        let before = preview.performance_snapshot();
        assert!(before.cpu_time_100ns.is_some());
        assert!(before.working_set_bytes.is_some_and(|bytes| bytes > 0));
        assert!(before.private_bytes.is_some_and(|bytes| bytes > 0));
        for pts in 0..12 {
            let frame = preview
                .render_frame(32, 24, [0.25, 0.5, 0.75, 1.0], pts)?
                .unwrap();
            preview.present_frame_in_rect(0, 0, 16, 12, &frame)?;
        }
        // Viewport dimensions do not change the source layout required by CopyResource.
        assert_eq!(preview.gpu.dimensions, (32, 24));
        let warm = preview.frame_pool_stats();
        assert_eq!(warm.texture_allocations, 3);
        assert_eq!(warm.frames_rendered, 12);
        assert_eq!(warm.pool_exhaustions, 0);
        assert_eq!(
            (
                warm.current_capacity,
                warm.current_width,
                warm.current_height
            ),
            (3, 32, 24)
        );
        let retained = (0..3)
            .map(|pts| {
                preview
                    .render_frame(32, 24, [0.0; 4], pts)
                    .map(Option::unwrap)
            })
            .collect::<Result<Vec<_>>>()?;
        assert!(preview.render_frame(32, 24, [0.0; 4], 20)?.is_none());
        assert!(preview.render_frame(0, 24, [0.0; 4], 20)?.is_none());
        assert!(preview.render_frame(16385, 24, [0.0; 4], 20).is_err());
        let exhausted = preview.frame_pool_stats();
        assert_eq!(exhausted.texture_allocations, 3);
        assert_eq!(exhausted.frames_rendered, 15);
        assert_eq!(exhausted.pool_exhaustions, 1);
        assert!(!preview.present_frame_in_rect(0, 0, 0, 12, &retained[0])?);
        assert!(
            preview
                .present_frame_in_rect(0, 0, 16385, 12, &retained[0])
                .is_err()
        );
        assert_eq!(preview.gpu.dimensions, (32, 24));
        assert_eq!(preview.frame_pool_stats(), exhausted);
        preview.render_frame(40, 30, [0.0; 4], 21)?;
        assert_eq!(preview.frame_pool_stats().texture_allocations, 6);
        assert_eq!(read_pixel(&preview, &retained[0])?, [0; 4]);
        let after = preview.performance_snapshot();
        assert!(after.cpu_time_100ns.unwrap() >= before.cpu_time_100ns.unwrap());
        Ok(())
    }

    #[test]
    fn retained_frames_bound_the_pool_and_survive_resize() -> Result<()> {
        let parent = test_parent()?;
        let mut preview = test_preview(&parent)?;
        let first = preview
            .render_frame(16, 16, [1.0, 0.0, 0.0, 1.0], 7)?
            .unwrap();
        let held = first.clone();
        let second = preview
            .render_frame(16, 16, [0.0, 1.0, 0.0, 1.0], 8)?
            .unwrap();
        let third = preview
            .render_frame(16, 16, [0.0, 0.0, 1.0, 1.0], 9)?
            .unwrap();
        assert!(preview.render_frame(16, 16, [0.0; 4], 10)?.is_none());
        assert_eq!((held.width(), held.height(), held.pts_ns()), (16, 16, 7));
        drop(first);
        assert!(preview.render_frame(16, 16, [0.0; 4], 11)?.is_none());
        let released_identity = Arc::as_ptr(&second.resource);
        drop(second);
        let reused = preview.render_frame(16, 16, [0.0; 4], 12)?.unwrap();
        assert_eq!(Arc::as_ptr(&reused.resource), released_identity);
        assert_eq!(read_pixel(&preview, &held)?, [0, 0, 255, 255]);
        assert!(preview.render_frame(16385, 16, [0.0; 4], 12).is_err());
        assert!(preview.render_frame(16, 16, [f32::NAN; 4], 12).is_err());
        assert!(preview.render_frame(0, 16, [0.0; 4], 12)?.is_none());
        assert_eq!(read_pixel(&preview, &held)?, [0, 0, 255, 255]);
        let resized = preview.render_frame(24, 20, [0.0; 4], 13)?.unwrap();
        assert_eq!((resized.width(), resized.height()), (24, 20));
        assert_eq!(read_pixel(&preview, &held)?, [0, 0, 255, 255]);
        preview.present_frame(0, 0, &held)?;
        assert_eq!(read_pixel(&preview, &third)?, [255, 0, 0, 255]);
        let other_parent = test_parent()?;
        let mut other = test_preview(&other_parent)?;
        assert!(other.present_frame(0, 0, &held).is_err());
        let adapter = preview.adapter_info()?;
        assert_eq!(adapter.name, preview.adapter_name()?);
        assert_eq!(adapter.feature_level, D3D_FEATURE_LEVEL_11_0.0 as u32);
        assert!(adapter.bgra8_texture2d && adapter.bgra8_render_target);
        drop(preview);
        std::thread::spawn(move || {
            fn assert_send_sync<T: Send + Sync>() {}
            assert_send_sync::<GpuFrame>();
            assert_eq!((held.width(), held.height(), held.pts_ns()), (16, 16, 7));
            drop(held);
        })
        .join()
        .unwrap();
        Ok(())
    }

    #[test]
    fn hardware_frame_survives_resize_and_releases_its_child_window() -> Result<()> {
        // SAFETY: creates an owned test window using a built-in system class and no user pointers.
        let parent = ChildWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Midulive GPU test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                128,
                128,
                None,
                None,
                None,
                None,
            )?
        });
        let raw = Win32WindowHandle::new(NonZeroIsize::new(parent.0.0 as isize).unwrap());
        // SAFETY: parent owns this live HWND and outlives both the borrowed handle and the preview.
        let handle = unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) };
        let mut preview = GpuPreview::attach(handle)?;
        let child = preview.child.0;
        assert!(!preview.adapter_name()?.is_empty());
        for (width, height) in [(64, 48), (80, 60), (64, 48)] {
            preview.draw(0, 0, width, height, [0.25, 0.5, 0.75, 1.0])?;
            let gpu = &preview.gpu;
            let frame = &gpu.pool.resources[0];
            let descriptor = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut staging = None;
            // SAFETY: the test's staging resource matches the GPU frame's layout and is not shared.
            unsafe {
                gpu.device
                    .CreateTexture2D(&descriptor, None, Some(&mut staging))?;
            }
            let staging = staging.unwrap();
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: the staging texture is CPU-readable; Map waits for the copy to complete.
            unsafe {
                gpu.context.CopyResource(&staging, &frame.texture);
                gpu.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            }
            // SAFETY: a successful Map exposes at least one BGRA pixel until Unmap below.
            let pixel =
                unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), 4) }.to_vec();
            // SAFETY: balances the successful Map, after the pixel data has been copied.
            unsafe {
                gpu.context.Unmap(&staging, 0);
            }
            // Hardware UNORM conversion can round a half-step to either adjacent byte.
            for (actual, expected) in pixel[..3].iter().zip([191u8, 128, 64]) {
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "unexpected GPU pixel: {pixel:?}"
                );
            }
            assert_eq!(pixel[3], 255);
        }
        let dimensions = preview.gpu.dimensions;
        preview.draw(0, 0, 0, 0, [0.0; 4])?;
        assert_eq!(preview.gpu.dimensions, dimensions);
        assert!(preview.draw(0, 0, 16385, 48, [0.0; 4]).is_err());
        assert_eq!(preview.gpu.dimensions, dimensions);
        drop(preview);
        // SAFETY: IsWindow only queries the OS handle table after the owner has been dropped.
        assert!(!unsafe { IsWindow(Some(child)) }.as_bool());
        Ok(())
    }
}
