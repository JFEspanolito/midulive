//! GPU-resident BGRA8-to-NV12 color conversion, rotation, and aspect-preserving scaling
//! using `ID3D11VideoDevice` and `ID3D11VideoContext`.
use std::{marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RECT},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
    },
    core::{Error, Interface, Result},
};

/// GPU-resident `NV12` texture produced by `GpuVideoProcessor` for hardware encoding.
#[derive(Clone)]
pub struct GpuNv12Frame(pub(crate) ID3D11Texture2D);

/// Thread-bound D3D11 video processor converting BGRA8 textures into `NV12` for hardware encoding.
pub struct GpuVideoProcessor {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: Option<ID3D11VideoProcessorEnumerator>,
    processor: Option<ID3D11VideoProcessor>,
    output_textures: [ID3D11Texture2D; 2],
    output_views: [ID3D11VideoProcessorOutputView; 2],
    next_slot: usize,
    input_dims: (u32, u32, u32),
    output_width: u32,
    output_height: u32,
    _thread: PhantomData<Rc<()>>,
}

impl GpuVideoProcessor {
    /// Creates a GPU video processor from a `DesktopCapture`'s D3D11 device/context.
    pub fn for_desktop_capture(
        capture: &crate::desktop::DesktopCapture,
        output_width: u32,
        output_height: u32,
    ) -> Result<Self> {
        Self::new(capture.device(), capture.context(), output_width, output_height)
    }

    /// Converts, rotates, and letterboxes a `GpuBgraFrame` into a GPU-resident `GpuNv12Frame`.
    pub fn process_gpu_frame(
        &mut self,
        frame: &crate::desktop::GpuBgraFrame,
        rotation_degrees: u32,
    ) -> Result<GpuNv12Frame> {
        self.process_bgra_to_nv12(&frame.0, rotation_degrees)
            .cloned()
            .map(GpuNv12Frame)
    }

    /// Creates a GPU video processor targeting `output_width x output_height` `NV12` textures.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        output_width: u32,
        output_height: u32,
    ) -> Result<Self> {
        if output_width < 16
            || output_height < 16
            || output_width % 2 != 0
            || output_height % 2 != 0
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let video_device: ID3D11VideoDevice = device.cast()?;
        let video_context: ID3D11VideoContext = context.cast()?;

        // Bootstrap enumerator at output dimensions to allocate the two NV12 output views.
        let (enumerator, processor) = create_processor(
            &video_device,
            output_width,
            output_height,
            output_width,
            output_height,
        )?;
        let (tex0, view0) =
            create_nv12_target(device, &video_device, &enumerator, output_width, output_height)?;
        let (tex1, view1) =
            create_nv12_target(device, &video_device, &enumerator, output_width, output_height)?;

        Ok(Self {
            video_device,
            video_context,
            enumerator: Some(enumerator),
            processor: Some(processor),
            output_textures: [tex0, tex1],
            output_views: [view0, view1],
            next_slot: 0,
            input_dims: (output_width, output_height, 0),
            output_width,
            output_height,
            _thread: PhantomData,
        })
    }

    /// Converts, rotates, and letterboxes `bgra_texture` into a GPU-resident `NV12` texture.
    pub fn process_bgra_to_nv12(
        &mut self,
        bgra_texture: &ID3D11Texture2D,
        rotation_degrees: u32,
    ) -> Result<&ID3D11Texture2D> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: valid ID3D11Texture2D reference.
        unsafe { bgra_texture.GetDesc(&mut desc) };
        if desc.Width == 0 || desc.Height == 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }

        if self.input_dims != (desc.Width, desc.Height, rotation_degrees) {
            let (oriented_w, oriented_h) = match rotation_degrees {
                90 | 270 => (desc.Height, desc.Width),
                _ => (desc.Width, desc.Height),
            };
            let (enumerator, processor) = create_processor(
                &self.video_device,
                oriented_w,
                oriented_h,
                self.output_width,
                self.output_height,
            )?;
            self.enumerator = Some(enumerator);
            self.processor = Some(processor);
            self.input_dims = (desc.Width, desc.Height, rotation_degrees);
        }

        let enumerator = self
            .enumerator
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        let processor = self
            .processor
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;

        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        // SAFETY: `bgra_texture` and `enumerator` belong to the same D3D11 device.
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                bgra_texture,
                enumerator,
                &input_view_desc,
                Some(&mut input_view),
            )?;
        }
        let input_view = input_view.ok_or_else(|| Error::from_hresult(E_FAIL))?;

        let (oriented_w, oriented_h) = match rotation_degrees {
            90 | 270 => (desc.Height, desc.Width),
            _ => (desc.Width, desc.Height),
        };
        let (dx, dy, dw, dh) = fit_rect(
            oriented_w,
            oriented_h,
            self.output_width,
            self.output_height,
        );
        let src_rect = RECT {
            left: 0,
            top: 0,
            right: desc.Width as i32,
            bottom: desc.Height as i32,
        };
        let dst_rect = RECT {
            left: dx as i32,
            top: dy as i32,
            right: (dx + dw) as i32,
            bottom: (dy + dh) as i32,
        };
        let target_rect = RECT {
            left: 0,
            top: 0,
            right: self.output_width as i32,
            bottom: self.output_height as i32,
        };
        let rotation = match rotation_degrees {
            90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
            270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
            _ => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
        };
        let slot = self.next_slot;
        self.next_slot = (self.next_slot + 1) % 2;

        // SAFETY: valid processor, context, input view, and NV12 output view on the same device.
        unsafe {
            self.video_context
                .VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&src_rect));
            self.video_context
                .VideoProcessorSetStreamDestRect(processor, 0, true, Some(&dst_rect));
            self.video_context
                .VideoProcessorSetOutputTargetRect(processor, true, Some(&target_rect));
            self.video_context
                .VideoProcessorSetStreamRotation(processor, 0, rotation != D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, rotation);

            // Input is full-range sRGB/BGRA; output is limited-range BT.709 NV12.
            let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: 0, // Usage=0 (playback), RGB_Range=0 (full), YCbCr_Matrix=0, xvYCC=0, Nominal_Range=0
            };
            let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                // YCbCr_Matrix=1 (BT.709) at bit 2, Nominal_Range=1 (16-235) at bit 4
                _bitfield: (1 << 2) | (1 << 4),
            };
            self.video_context
                .VideoProcessorSetStreamColorSpace(processor, 0, &in_cs);
            self.video_context
                .VideoProcessorSetOutputColorSpace(processor, &out_cs);

            let bg = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    RGBA: D3D11_VIDEO_COLOR_RGBA {
                        R: 0.0,
                        G: 0.0,
                        B: 0.0,
                        A: 1.0,
                    },
                },
            };
            self.video_context
                .VideoProcessorSetOutputBackgroundColor(processor, false, &bg);

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let streams = [stream];
            let res = self
                .video_context
                .VideoProcessorBlt(processor, &self.output_views[slot], 0, &streams);
            // SAFETY: release the ManuallyDrop input view ownership regardless of Blt result.
            let mut stream_arr = streams;
            drop(std::mem::ManuallyDrop::take(&mut stream_arr[0].pInputSurface));
            res?;
        }

        Ok(&self.output_textures[slot])
    }
}

fn create_processor(
    video_device: &ID3D11VideoDevice,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
) -> Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)> {
    let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        InputWidth: in_w,
        InputHeight: in_h,
        OutputFrameRate: DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        },
        OutputWidth: out_w,
        OutputHeight: out_h,
        Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    };
    // SAFETY: valid D3D11_VIDEO_PROCESSOR_CONTENT_DESC on `video_device`.
    unsafe {
        let enumerator = video_device.CreateVideoProcessorEnumerator(&content_desc)?;
        let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
        Ok((enumerator, processor))
    }
}

fn create_nv12_target(
    device: &ID3D11Device,
    video_device: &ID3D11VideoDevice,
    enumerator: &ID3D11VideoProcessorEnumerator,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)> {
    let tex_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: valid NV12 texture descriptor on `device`.
    unsafe { device.CreateTexture2D(&tex_desc, None, Some(&mut texture))? };
    let texture = texture.ok_or_else(|| Error::from_hresult(E_FAIL))?;

    let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
        },
    };
    let mut view = None;
    // SAFETY: `texture` and `enumerator` belong to the same D3D11 device.
    unsafe {
        video_device.CreateVideoProcessorOutputView(
            &texture,
            enumerator,
            &view_desc,
            Some(&mut view),
        )?;
    }
    let view = view.ok_or_else(|| Error::from_hresult(E_FAIL))?;
    Ok((texture, view))
}

fn fit_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
    let sw = src_w as u64;
    let sh = src_h as u64;
    let dw = dst_w as u64;
    let dh = dst_h as u64;
    if sw * dh > dw * sh {
        let h = ((dw * sh) / sw).max(1) as u32;
        (0, (dst_h - h) / 2, dst_w, h)
    } else {
        let w = ((dh * sw) / sh).max(1) as u32;
        ((dst_w - w) / 2, 0, w, dst_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::VideoEncoder;
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
    };

    #[test]
    fn gpu_processor_converts_rotates_and_feeds_hardware_encoder() {
        let mut device = None;
        let mut context = None;
        // SAFETY: creating a local hardware D3D11 device with video support.
        let created = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        if created.is_err() {
            return;
        }
        let device = device.unwrap();
        let context = context.unwrap();

        let Ok(mut processor) = GpuVideoProcessor::new(&device, &context, 640, 360) else {
            return;
        };

        let bgra_desc = D3D11_TEXTURE2D_DESC {
            Width: 360,
            Height: 640,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut bgra_tex = None;
        // SAFETY: valid BGRA8 texture descriptor on `device`.
        unsafe { device.CreateTexture2D(&bgra_desc, None, Some(&mut bgra_tex)) }.unwrap();
        let bgra_tex = bgra_tex.unwrap();

        let mut encoder =
            VideoEncoder::new_with_device(640, 360, 30, 2_000_000, Some(&device)).unwrap();
        let mut encoded = Vec::new();
        for i in 0..4u64 {
            let nv12_tex = processor.process_bgra_to_nv12(&bgra_tex, 90).unwrap();
            encoded.extend(
                encoder
                    .encode_nv12_texture(nv12_tex, i * 33_333_300)
                    .unwrap(),
            );
        }
        encoded.extend(encoder.finish().unwrap());
        assert_eq!(encoded.len(), 4);
        assert!(encoded[0].keyframe);
    }
}
