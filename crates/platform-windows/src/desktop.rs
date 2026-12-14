//! Desktop Duplication baseline. Readback is explicit; this is not a zero-copy encoder path.
use std::{marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW},
        },
    },
    core::{Error, Interface, PCWSTR, Result},
};

/// Attached desktop output, identified by its Windows display device name.
#[derive(Clone, Debug)]
pub struct DisplayInfo {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub primary: bool,
    pub rotated: bool,
}

fn desktop_outputs() -> Result<Vec<(IDXGIAdapter1, IDXGIOutput, DisplayInfo)>> {
    let mut outputs = Vec::new();
    // SAFETY: DXGI enumeration owns its COM references; GDI receives a live, terminated
    // device name and an initialized, correctly sized DEVMODEW output structure.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for adapter_index in 0..64 {
            let adapter = match factory.EnumAdapters1(adapter_index) {
                Ok(adapter) => adapter,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            for output_index in 0..64 {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(output) => output,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(error) => return Err(error),
                };
                let desc = output.GetDesc()?;
                if !desc.AttachedToDesktop.as_bool() { continue; }
                let rect = desc.DesktopCoordinates;
                let mut mode = DEVMODEW {
                    dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                    ..Default::default()
                };
                let refresh_hz = if EnumDisplaySettingsW(PCWSTR(desc.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool() {
                    mode.dmDisplayFrequency
                } else { 0 };
                let len = desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(desc.DeviceName.len());
                let display = DisplayInfo {
                    device_name: String::from_utf16_lossy(&desc.DeviceName[..len]),
                    width: (rect.right - rect.left).max(0) as u32,
                    height: (rect.bottom - rect.top).max(0) as u32,
                    refresh_hz,
                    primary: rect.left <= 0 && rect.top <= 0 && rect.right > 0 && rect.bottom > 0,
                    rotated: desc.Rotation != DXGI_MODE_ROTATION_IDENTITY,
                };
                outputs.push((adapter.clone(), output, display));
            }
        }
    }
    Ok(outputs)
}

pub fn desktop_displays() -> Result<Vec<DisplayInfo>> {
    Ok(desktop_outputs()?.into_iter().map(|(_, _, display)| display).collect())
}

fn select_display(displays: &[DisplayInfo], name: Option<&str>) -> Result<usize> {
    displays.iter().position(|display| match name {
        Some(name) => display.device_name == name,
        None => display.primary,
    }).ok_or_else(|| Error::new(E_FAIL, "Selected desktop display is unavailable"))
}

/// Owned, tightly packed BGRA8 pixels. No native mapped pointer escapes its owner.
pub struct CapturedVideo {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub bgra: Vec<u8>,
}

/// Primary desktop capture, bound to the creating thread and immediate context.
/// Secure desktops, protected content and rotated monitors are not supported.
pub struct DesktopCapture {
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    width: u32,
    height: u32,
    device_name: String,
    _thread: PhantomData<Rc<()>>,
}

struct AcquiredFrame(IDXGIOutputDuplication);
impl Drop for AcquiredFrame {
    fn drop(&mut self) {
        // SAFETY: created only after successful acquisition; exactly one release per acquired frame.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

impl DesktopCapture {
    pub fn new() -> Result<Self> {
        Self::for_display(None)
    }

    pub fn for_display(device_name: Option<&str>) -> Result<Self> {
        let mut outputs = desktop_outputs()?;
        let displays: Vec<_> = outputs.iter().map(|(_, _, display)| display.clone()).collect();
        let index = select_display(&displays, device_name)?;
        let (adapter, output, display) = outputs.swap_remove(index);
        if display.rotated {
            return Err(Error::new(E_INVALIDARG, "Rotated displays are not supported yet"));
        }
        // SAFETY: read-only factory/adapter/output enumeration; no raw application pointers.
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let context = context.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let desc = duplication.GetDesc();
            if desc.ModeDesc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(Error::new(
                    E_FAIL,
                    "Desktop duplication did not provide BGRA8 pixels",
                ));
            }
            Ok(Self {
                width: desc.ModeDesc.Width,
                height: desc.ModeDesc.Height,
                device_name: display.device_name,
                duplication,
                staging: None,
                context,
                device,
                _thread: PhantomData,
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Nonblocking acquisition. `None` means no changed desktop frame is ready.
    /// The caller may repeat the previous owned frame on its output clock.
    pub fn capture(&mut self) -> Result<Option<CapturedVideo>> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: live duplication interface, valid output slots, zero timeout.
        match unsafe {
            self.duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
        } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => {
                // Rebuild only after the failed acquisition, so no outstanding frame is released twice.
                *self = Self::for_display(Some(&self.device_name))?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        let _release = AcquiredFrame(self.duplication.clone());
        let texture = resource
            .ok_or_else(|| Error::from_hresult(E_FAIL))?
            .cast::<ID3D11Texture2D>()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the acquired resource remains live until _release drops after CPU copy completes.
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Width == 0 || desc.Height == 0 || desc.Width > 16384 || desc.Height > 16384 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if self.staging.is_none() || (self.width, self.height) != (desc.Width, desc.Height) {
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            };
            let mut staging = None;
            // SAFETY: descriptor requests CPU-readable staging storage without shared/GPU binding flags.
            unsafe {
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))?
            };
            self.staging = staging;
            self.width = desc.Width;
            self.height = desc.Height;
        }
        let staging = self
            .staging
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let stride = self.width as usize * 4;
        let mut pixels = vec![0; stride * self.height as usize];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: same-device resources with identical dimensions/format. Map waits for ordered copy.
        unsafe {
            self.context.CopyResource(staging, &texture);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        if mapped.pData.is_null() || (mapped.RowPitch as usize) < stride {
            // SAFETY: Map succeeded, so the staging subresource must be unmapped on this path too.
            unsafe { self.context.Unmap(staging, 0) };
            return Err(Error::from_hresult(E_FAIL));
        }
        for row in 0..self.height as usize {
            // SAFETY: Map supplies at least RowPitch bytes per row for the validated texture height.
            // Destination owns precisely width*4 bytes per row; mapped memory never escapes this call.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    mapped
                        .pData
                        .cast::<u8>()
                        .add(row * mapped.RowPitch as usize),
                    pixels.as_mut_ptr().add(row * stride),
                    stride,
                );
            }
        }
        // SAFETY: exactly one Unmap for the successful Map after all CPU reads finish.
        unsafe { self.context.Unmap(staging, 0) };
        Ok(Some(CapturedVideo {
            width: self.width,
            height: self.height,
            stride,
            bgra: pixels,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_primary_or_explicit_monitor_without_fallback() {
        let displays: Vec<_> = (0..3).map(|i| DisplayInfo {
            device_name: format!("DISPLAY{i}"),
            width: 2560, height: 1440, refresh_hz: 60, primary: i == 1,
            rotated: false,
        }).collect();
        assert_eq!(select_display(&displays, None).unwrap(), 1);
        assert_eq!(select_display(&displays, Some("DISPLAY2")).unwrap(), 2);
        assert!(select_display(&displays, Some("missing")).is_err());
        assert!(select_display(&[], None).is_err());
    }

    #[test]
    #[ignore = "requires an unlocked interactive desktop with attached displays"]
    fn captures_each_attached_monitor() {
        let displays = desktop_displays().unwrap();
        assert!(!displays.is_empty());
        for display in &displays {
            println!("Detected {}: {}x{}, {} Hz, primary={}, rotated={}", display.device_name, display.width, display.height, display.refresh_hz, display.primary, display.rotated);
        }
        for display in displays.into_iter().filter(|d| !d.rotated) {
            let mut capture = DesktopCapture::for_display(Some(&display.device_name)).unwrap();
            assert_eq!(capture.dimensions(), (display.width, display.height));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                if let Some(frame) = capture.capture().unwrap() {
                    assert_eq!((frame.width, frame.height), (display.width, display.height));
                    assert_eq!(frame.bgra.len(), frame.stride * frame.height as usize);
                    println!("Captured {}: {}x{} at {} Hz", display.device_name, frame.width, frame.height, display.refresh_hz);
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "no frame for selected monitor");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    #[test]
    #[ignore = "requires an unlocked interactive primary desktop; exercised by the live self-test"]
    fn captures_owned_primary_desktop_pixels() {
        let mut capture = DesktopCapture::new().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if let Some(frame) = capture.capture().unwrap() {
                assert!(frame.width > 0 && frame.height > 0);
                assert_eq!(frame.bgra.len(), frame.stride * frame.height as usize);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no desktop frame arrived"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
