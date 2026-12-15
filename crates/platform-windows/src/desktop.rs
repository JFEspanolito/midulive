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

pub(crate) fn desktop_pixels(
    source: &[u8], width: u32, height: u32, pitch: usize, rotation: DXGI_MODE_ROTATION,
) -> Result<CapturedVideo> {
    let source_len = mapped_pixel_len(width, height, pitch)?;
    if source.len() < source_len {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let (out_width, out_height) = match rotation {
        DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED | DXGI_MODE_ROTATION_ROTATE180 => (width, height),
        DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => (height, width),
        _ => return Err(Error::new(E_INVALIDARG, "Unknown desktop rotation")),
    };
    let stride = out_width as usize * 4;
    let mut bgra = vec![0; stride * out_height as usize];
    for y in 0..height as usize {
        if rotation == DXGI_MODE_ROTATION_IDENTITY || rotation == DXGI_MODE_ROTATION_UNSPECIFIED {
            bgra[y * stride..(y + 1) * stride]
                .copy_from_slice(&source[y * pitch..y * pitch + stride]);
            continue;
        }
        for x in 0..width as usize {
            // DXGI supplies the unrotated texture. Apply its output rotation clockwise,
            // matching Microsoft's Desktop Duplication sample's destination coordinates.
            let (out_x, out_y) = match rotation {
                DXGI_MODE_ROTATION_ROTATE90 => (height as usize - 1 - y, x),
                DXGI_MODE_ROTATION_ROTATE180 => (width as usize - 1 - x, height as usize - 1 - y),
                DXGI_MODE_ROTATION_ROTATE270 => (y, width as usize - 1 - x),
                _ => unreachable!(),
            };
            let src = y * pitch + x * 4;
            let dest = out_y * stride + out_x * 4;
            bgra[dest..dest + 4].copy_from_slice(&source[src..src + 4]);
        }
    }
    Ok(CapturedVideo { width: out_width, height: out_height, stride, bgra })
}

pub(crate) fn mapped_pixel_len(width: u32, height: u32, pitch: usize) -> Result<usize> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 || pitch < width as usize * 4 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    // Do not require readable padding beyond the final pixel of the final row.
    pitch.checked_mul(height as usize - 1)
        .and_then(|length| length.checked_add(width as usize * 4))
        .filter(|&length| length <= isize::MAX as usize)
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))
}

/// Primary desktop capture, bound to the creating thread and immediate context.
/// Secure desktops and protected content are not supported.
/// GPU-resident BGRA8 texture acquired from `DesktopCapture`.
#[derive(Clone)]
pub struct GpuBgraFrame(pub(crate) ID3D11Texture2D);

pub struct DesktopCapture {
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    staging_dimensions: (u32, u32),
    gpu_copy: Option<ID3D11Texture2D>,
    gpu_copy_dimensions: (u32, u32),
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    width: u32,
    height: u32,
    rotation: DXGI_MODE_ROTATION,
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
        // SAFETY: read-only factory/adapter/output enumeration; no raw application pointers.
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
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
                width: display.width,
                height: display.height,
                rotation: desc.Rotation,
                device_name: display.device_name,
                duplication,
                staging: None,
                staging_dimensions: (0, 0),
                gpu_copy: None,
                gpu_copy_dimensions: (0, 0),
                context,
                device,
                _thread: PhantomData,
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub fn rotation_degrees(&self) -> u32 {
        match self.rotation {
            DXGI_MODE_ROTATION_ROTATE90 => 90,
            DXGI_MODE_ROTATION_ROTATE180 => 180,
            DXGI_MODE_ROTATION_ROTATE270 => 270,
            _ => 0,
        }
    }

    /// Nonblocking GPU-resident acquisition. Copies the acquired DXGI surface into a reusable
    /// `D3D11_USAGE_DEFAULT` BGRA8 texture on the same device without CPU readback.
    pub fn capture_gpu_frame(&mut self) -> Result<Option<GpuBgraFrame>> {
        self.capture_gpu_texture().map(|opt| opt.map(GpuBgraFrame))
    }

    /// Copies a `GpuBgraFrame` back to CPU memory (e.g., for preview display).
    pub fn readback_gpu_frame(&mut self, frame: &GpuBgraFrame) -> Result<CapturedVideo> {
        self.readback_gpu_texture(&frame.0)
    }

    /// Nonblocking GPU-resident acquisition. Copies the acquired DXGI surface into a reusable
    /// `D3D11_USAGE_DEFAULT` BGRA8 texture on the same device without CPU readback.
    pub fn capture_gpu_texture(&mut self) -> Result<Option<ID3D11Texture2D>> {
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
        // SAFETY: the acquired resource remains live until _release drops after CopyResource.
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Width == 0 || desc.Height == 0 || desc.Width > 16384 || desc.Height > 16384 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if self.gpu_copy.is_none() || self.gpu_copy_dimensions != (desc.Width, desc.Height) {
            let copy_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            let mut copy = None;
            // SAFETY: descriptor creates a GPU-only texture on the same D3D11 device.
            unsafe {
                self.device
                    .CreateTexture2D(&copy_desc, None, Some(&mut copy))?
            };
            self.gpu_copy = copy;
            self.gpu_copy_dimensions = (desc.Width, desc.Height);
        }
        let copy = self
            .gpu_copy
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        // SAFETY: both textures belong to `self.device` with identical format and dimensions.
        unsafe { self.context.CopyResource(copy, &texture) };
        Ok(Some(copy.clone()))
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
        let frame = self.readback_gpu_texture(&texture)?;
        Ok(Some(frame))
    }

    /// Copies a GPU BGRA8 texture on `self.device` to an owned CPU `CapturedVideo` (used for preview
    /// or software fallback).
    pub fn readback_gpu_texture(&mut self, texture: &ID3D11Texture2D) -> Result<CapturedVideo> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the acquired resource remains live until _release drops after CPU copy completes.
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Width == 0 || desc.Height == 0 || desc.Width > 16384 || desc.Height > 16384 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if self.staging.is_none() || self.staging_dimensions != (desc.Width, desc.Height) {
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
            self.staging_dimensions = (desc.Width, desc.Height);
        }
        let staging = self
            .staging
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: same-device resources with identical dimensions/format. Map waits for ordered copy.
        unsafe {
            self.context.CopyResource(staging, texture);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        // Keep every fallible readback step inside this closure so successful Map always
        // reaches Unmap before propagating errors; acquired-frame ownership stays unchanged.
        let frame = (|| {
            if mapped.pData.is_null() { return Err(Error::from_hresult(E_FAIL)); }
            let length = mapped_pixel_len(desc.Width, desc.Height, mapped.RowPitch as usize)?;
            // SAFETY: Map supplies RowPitch bytes for each row of this validated BGRA8
            // staging texture. The slice ends at the last pixel, and cannot escape the copy.
            let source = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), length) };
            desktop_pixels(source, desc.Width, desc.Height, mapped.RowPitch as usize, self.rotation)
        })();
        // SAFETY: exactly one Unmap for the successful Map after all CPU reads finish.
        unsafe { self.context.Unmap(staging, 0) };
        let frame = frame?;
        self.width = frame.width;
        self.height = frame.height;
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each pixel has distinct BGRA channels, and each source row ends in padding.
    fn assert_oriented(rotation: DXGI_MODE_ROTATION, dimensions: (u32, u32), expected: &[u8]) {
        let mut source = Vec::new();
        for row in [[1, 2, 3], [4, 5, 6]] {
            for id in row { source.extend_from_slice(&[id, id + 10, id + 20, 255]); }
            source.extend_from_slice(&[99; 4]);
        }
        let frame = desktop_pixels(&source, 3, 2, 16, rotation).unwrap();
        assert_eq!((frame.width, frame.height), dimensions);
        assert_eq!(frame.stride, dimensions.0 as usize * 4);
        let expected: Vec<_> = expected.iter().flat_map(|&id| [id, id + 10, id + 20, 255]).collect();
        assert_eq!(frame.bgra, expected);
    }

    #[test]
    fn identity_preserves_pixels_and_discards_row_padding() {
        assert_oriented(DXGI_MODE_ROTATION_IDENTITY, (3, 2), &[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn rotates_90_to_portrait_with_correct_corners() {
        assert_oriented(DXGI_MODE_ROTATION_ROTATE90, (2, 3), &[4, 1, 5, 2, 6, 3]);
    }

    #[test]
    fn rotates_180_with_correct_corners() {
        assert_oriented(DXGI_MODE_ROTATION_ROTATE180, (3, 2), &[6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn rotates_270_to_portrait_with_correct_corners() {
        assert_oriented(DXGI_MODE_ROTATION_ROTATE270, (2, 3), &[3, 6, 2, 5, 1, 4]);
    }

    #[test]
    fn full_hd_padded_surface_preserves_display_corners_and_owned_pixels() {
        let pitch = 1920 * 4 + 256;
        // The final row deliberately has no trailing padding.
        let mut source = vec![0; pitch * 1079 + 1920 * 4];
        for (x, y, color) in [(0, 0, 1), (1919, 0, 2), (0, 1079, 3), (1919, 1079, 4)] {
            source[y * pitch + x * 4..y * pitch + x * 4 + 4].fill(color);
        }
        for (rotation, dimensions, corners) in [
            (DXGI_MODE_ROTATION_IDENTITY, (1920, 1080), [1, 2, 3, 4]),
            (DXGI_MODE_ROTATION_ROTATE90, (1080, 1920), [3, 1, 4, 2]),
            (DXGI_MODE_ROTATION_ROTATE180, (1920, 1080), [4, 3, 2, 1]),
            (DXGI_MODE_ROTATION_ROTATE270, (1080, 1920), [2, 4, 1, 3]),
        ] {
            let frame = desktop_pixels(&source, 1920, 1080, pitch, rotation).unwrap();
            assert_eq!((frame.width, frame.height), dimensions);
            assert_eq!(frame.stride, dimensions.0 as usize * 4);
            assert_eq!(frame.bgra.len(), frame.stride * dimensions.1 as usize);
            let last_row = (dimensions.1 as usize - 1) * frame.stride;
            let last_column = frame.stride - 4;
            for (offset, color) in [0, last_column, last_row, last_row + last_column].into_iter().zip(corners) {
                assert_eq!(&frame.bgra[offset..offset + 4], &[color; 4]);
            }
        }
        let owned = desktop_pixels(&source, 1920, 1080, pitch, DXGI_MODE_ROTATION_ROTATE90).unwrap();
        source.fill(99);
        assert_eq!(&owned.bgra[..4], &[3; 4]);
    }

    #[test]
    fn rejects_invalid_source_layout_before_reading_pixels() {
        for (width, height, pitch) in [(0, 2, 16), (3, 0, 16), (16385, 2, 65540), (3, 16385, 16), (3, 2, 11), (3, 3, usize::MAX)] {
            assert!(desktop_pixels(&[0; 32], width, height, pitch, DXGI_MODE_ROTATION_IDENTITY).is_err());
        }
        assert!(desktop_pixels(&[0; 27], 3, 2, 16, DXGI_MODE_ROTATION_ROTATE90).is_err());
        assert!(desktop_pixels(&[0; 32], 3, 2, 16, DXGI_MODE_ROTATION(99)).is_err());
        assert_oriented(DXGI_MODE_ROTATION_UNSPECIFIED, (3, 2), &[1, 2, 3, 4, 5, 6]);
    }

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
        for display in displays {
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
