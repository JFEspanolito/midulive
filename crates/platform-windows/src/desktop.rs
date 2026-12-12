//! Desktop Duplication baseline. Readback is explicit; this is not a zero-copy encoder path.
use std::{marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HMODULE},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, Result},
};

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
        // SAFETY: read-only factory/adapter/output enumeration; no raw application pointers.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut selected = None;
            'adapters: for adapter_index in 0..64 {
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
                    let rect = desc.DesktopCoordinates;
                    if desc.AttachedToDesktop.as_bool()
                        && rect.left <= 0
                        && rect.top <= 0
                        && rect.right > 0
                        && rect.bottom > 0
                    {
                        if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                            return Err(Error::new(
                                E_INVALIDARG,
                                "Rotated primary displays are not supported yet",
                            ));
                        }
                        selected = Some((adapter, output));
                        break 'adapters;
                    }
                }
            }
            let (adapter, output) = selected
                .ok_or_else(|| Error::new(E_FAIL, "No primary desktop output is available"))?;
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
                *self = Self::new()?;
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
