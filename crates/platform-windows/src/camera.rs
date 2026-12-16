//! Windows UVC / virtual camera enumeration and capture via Media Foundation `IMFSourceReader`.
use crate::CapturedVideo;
use std::{marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Media::MediaFoundation::*,
        System::Com::*,
    },
    core::{Error, Result},
};

/// Discovered Windows video capture device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraInfo {
    pub symbolic_link: String,
    pub name: String,
}

struct CameraRuntime {
    owns_com: bool,
    _thread: PhantomData<Rc<()>>,
}

impl CameraRuntime {
    fn new() -> Result<Self> {
        // SAFETY: apartment initialization is balanced on this same thread.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_err() && status != RPC_E_CHANGED_MODE {
            return Err(Error::from_hresult(status));
        }
        let owns_com = status.is_ok();
        // SAFETY: initialize MF before enumerating or reading camera devices.
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            if owns_com {
                // SAFETY: balances successful CoInitializeEx on the same thread.
                unsafe { CoUninitialize() };
            }
            return Err(error);
        }
        Ok(Self {
            owns_com,
            _thread: PhantomData,
        })
    }
}

impl Drop for CameraRuntime {
    fn drop(&mut self) {
        // SAFETY: balanced with MFStartup in CameraRuntime::new.
        let _ = unsafe { MFShutdown() };
        if self.owns_com {
            // SAFETY: balanced with CoInitializeEx on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Lists connected Windows video capture devices (webcams and virtual cameras).
pub fn available_cameras() -> Result<Vec<CameraInfo>> {
    let _runtime = CameraRuntime::new()?;
    let activates = enumerate_camera_activates()?;
    let mut cameras = Vec::with_capacity(activates.len());
    for activate in activates {
        let name = read_activate_string(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
            .unwrap_or_else(|| "Camera".to_string());
        let symbolic_link = read_activate_string(
            &activate,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
        )
        .unwrap_or_default();
        if !symbolic_link.is_empty() {
            cameras.push(CameraInfo {
                symbolic_link,
                name,
            });
        }
    }
    Ok(cameras)
}

/// Thread-bound synchronous camera reader outputting top-down BGRA8 frames.
pub struct CameraCapture {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    stride: i32,
    _runtime: CameraRuntime,
}

impl CameraCapture {
    /// Opens the camera matching `symbolic_link`, or the first available camera when `None`.
    pub fn open(symbolic_link: Option<&str>) -> Result<Self> {
        let runtime = CameraRuntime::new()?;
        let activates = enumerate_camera_activates()?;
        let selected = activates.into_iter().find(|activate| {
            let Some(target) = symbolic_link else {
                return true;
            };
            read_activate_string(
                activate,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            )
            .is_some_and(|link| link == target)
        });
        let activate = selected.ok_or_else(|| Error::new(E_FAIL, "Selected camera unavailable"))?;

        // SAFETY: COM and MF are initialized on this thread; `activate` creates an IMFMediaSource.
        let source: IMFMediaSource = unsafe { activate.ActivateObject()? };
        // SAFETY: enable MF video processing so YUY2/NV12/MJPEG cameras convert to RGB32/BGRA.
        let reader_attrs = unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            attrs
        };
        // SAFETY: `source` and `reader_attrs` are valid COM objects on this thread.
        let reader: IMFSourceReader =
            unsafe { MFCreateSourceReaderFromMediaSource(&source, Some(&reader_attrs))? };

        // SAFETY: request RGB32 (BGRA8) output from the first video stream.
        unsafe {
            let target_type = MFCreateMediaType()?;
            target_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            target_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &target_type,
            )?;
        }

        // SAFETY: query negotiated frame size and stride from the active media type.
        let (width, height, stride) = unsafe {
            let current =
                reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
            let frame_size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = (frame_size >> 32) as u32;
            let height = frame_size as u32;
            if width == 0 || height == 0 {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            let default_stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|raw| raw as i32)
                .unwrap_or((width * 4) as i32);
            (width, height, default_stride)
        };

        Ok(Self {
            reader,
            width,
            height,
            stride,
            _runtime: runtime,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Reads the next camera frame as top-down BGRA8 pixels.
    pub fn capture(&mut self) -> Result<Option<CapturedVideo>> {
        let mut stream_index = 0u32;
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample = None;
        // SAFETY: valid IMFSourceReader and writable output slots on the owning thread.
        unsafe {
            self.reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                Some(&mut stream_index),
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Err(Error::new(E_FAIL, "Camera stream ended"));
        }
        if flags & MF_SOURCE_READERF_STREAMTICK.0 as u32 != 0 {
            return Ok(None);
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        // SAFETY: sample is owned; ConvertToContiguousBuffer provides a lockable byte slice.
        let bytes = unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            if ptr.is_null() && len != 0 {
                let _ = buffer.Unlock();
                return Err(Error::from_hresult(E_FAIL));
            }
            let copy = if len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(ptr, len as usize).to_vec()
            };
            buffer.Unlock()?;
            copy
        };
        copy_bgra_rows(&bytes, self.width, self.height, self.stride).map(Some)
    }
}

fn copy_bgra_rows(
    source: &[u8],
    width: u32,
    height: u32,
    stride: i32,
) -> Result<CapturedVideo> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    let abs_stride = stride.unsigned_abs() as usize;
    if abs_stride < row_bytes {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let required = abs_stride
        .checked_mul(height as usize)
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    if source.len() < required {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let mut bgra = Vec::with_capacity(row_bytes * height as usize);
    for y in 0..height as usize {
        let src_row = if stride >= 0 {
            y
        } else {
            height as usize - 1 - y
        };
        let start = src_row * abs_stride;
        bgra.extend_from_slice(&source[start..start + row_bytes]);
    }
    Ok(CapturedVideo {
        width,
        height,
        stride: row_bytes,
        bgra,
    })
}

fn enumerate_camera_activates() -> Result<Vec<IMFActivate>> {
    // SAFETY: MF is initialized; build attribute filter for video capture devices.
    let attrs = unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| Error::from_hresult(E_FAIL))?;
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        attrs
    };
    let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: `ptr` is freed via CoTaskMemFree after taking ownership of each slot.
    unsafe { MFEnumDeviceSources(&attrs, &mut ptr, &mut count)? };
    let mut out = Vec::new();
    if !ptr.is_null() && count > 0 {
        // SAFETY: MFEnumDeviceSources allocated `count` Option<IMFActivate> slots.
        let slice = unsafe { std::slice::from_raw_parts_mut(ptr, count as usize) };
        for slot in slice {
            if let Some(activate) = slot.take() {
                out.push(activate);
            }
        }
        // SAFETY: array elements were moved out above.
        unsafe { CoTaskMemFree(Some(ptr as *const _)) };
    }
    Ok(out)
}

fn read_activate_string(activate: &IMFActivate, key: &windows::core::GUID) -> Option<String> {
    // SAFETY: valid IMFActivate; length query followed by exact-sized UTF-16 buffer.
    unsafe {
        let length = activate.GetStringLength(key).ok()?;
        let mut buf = vec![0u16; length as usize + 1];
        let mut written = 0u32;
        activate.GetString(key, &mut buf, Some(&mut written)).ok()?;
        let end = (written as usize).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn available_cameras_enumerates_without_error() {
        let cameras = available_cameras().unwrap();
        for cam in &cameras {
            assert!(!cam.symbolic_link.is_empty());
        }
    }

    #[test]
    fn open_missing_camera_returns_error() {
        assert!(CameraCapture::open(Some("nonexistent-camera-symbolic-link")).is_err());
    }

    #[test]
    fn copy_bgra_rows_handles_positive_and_negative_stride() {
        let src = vec![
            1, 2, 3, 4, 5, 6, 7, 8, 99, 99, 99, 99, // row 0 (stride 12)
            9, 10, 11, 12, 13, 14, 15, 16, 99, 99, 99, 99, // row 1
        ];
        let top_down = copy_bgra_rows(&src, 2, 2, 12).unwrap();
        assert_eq!(top_down.stride, 8);
        assert_eq!(top_down.bgra, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);

        let bottom_up = copy_bgra_rows(&src, 2, 2, -12).unwrap();
        assert_eq!(bottom_up.bgra, [9, 10, 11, 12, 13, 14, 15, 16, 1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
