//! Safe Windows startup and GPU preview infrastructure. No streaming engine yet.
#![cfg(target_os = "windows")]
#![deny(unsafe_op_in_unsafe_fn)]

use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::{marker::PhantomData, rc::Rc};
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

struct Frame {
    texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    back_buffer: ID3D11Texture2D,
}

struct Gpu {
    frame: Option<Frame>,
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
            frame: None,
            swap_chain: swap_chain.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            context: context.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            device: device.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            dimensions: (0, 0),
        })
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if self.dimensions == (width, height) && self.frame.is_some() {
            return Ok(());
        }
        // Drop every back-buffer reference before resizing the swap chain.
        self.frame = None;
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
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: the device is live, descriptors are initialized, and outputs are valid writable slots.
        unsafe {
            self.device
                .CreateTexture2D(&descriptor, None, Some(&mut texture))?;
        }
        let texture = texture.ok_or_else(|| Error::from_hresult(E_FAIL))?;
        // SAFETY: the texture belongs to this device and supports render-target views.
        unsafe {
            self.device
                .CreateRenderTargetView(&texture, None, Some(&mut view))?;
        }
        // SAFETY: buffer zero exists in the initialized two-buffer swap chain.
        let back_buffer = unsafe { self.swap_chain.GetBuffer::<ID3D11Texture2D>(0)? };
        self.frame = Some(Frame {
            texture,
            view: view.ok_or_else(|| Error::from_hresult(E_FAIL))?,
            back_buffer,
        });
        self.dimensions = (width, height);
        Ok(())
    }

    fn present(&self, color: [f32; 4]) -> Result<()> {
        let frame = self
            .frame
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        // SAFETY: all resources share this device, dimensions, format, sample count and UI thread.
        // Render into a reusable GPU texture, then copy GPU-to-GPU into the presentation buffer.
        unsafe {
            self.context.ClearRenderTargetView(&frame.view, &color);
            self.context
                .CopyResource(&frame.back_buffer, &frame.texture);
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()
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
        // SAFETY: the device owns this adapter, and the returned descriptor contains an inline UTF-16 name.
        let description = unsafe { dxgi.GetAdapter()?.GetDesc()? };
        let length = description
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(description.Description.len());
        Ok(String::from_utf16_lossy(&description.Description[..length]))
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
        // SAFETY: the child is owned by this UI thread; dimensions fit i32 and no pointers are passed.
        unsafe {
            SetWindowPos(
                self.child.0,
                None,
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )?;
        }
        self.gpu.resize(width, height)?;
        self.gpu.present(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::Win32WindowHandle;
    use std::num::NonZeroIsize;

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
            let frame = gpu.frame.as_ref().unwrap();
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
