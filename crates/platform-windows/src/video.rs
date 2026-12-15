//! Functional software H.264 baseline using the Windows Media Foundation encoder.
//! Desktop readback and BGRA-to-NV12 conversion use CPU memory; hardware encode is not claimed.
use super::desktop::CapturedVideo;
use std::{marker::PhantomData, mem::ManuallyDrop, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Media::MediaFoundation::*,
        System::{Com::*, Variant::*},
    },
    core::{Error, Interface, Result},
};

/// AVCC access unit, with presentation timestamp on the caller's session clock.
pub struct EncodedVideo {
    pub data: Vec<u8>,
    pub pts_ns: u64,
    pub keyframe: bool,
}

struct MediaRuntime {
    owns_com: bool,
    _thread: PhantomData<Rc<()>>,
}
impl MediaRuntime {
    fn new() -> Result<Self> {
        // SAFETY: apartment initialization is balanced on this same thread. An existing apartment
        // is accepted without acquiring an uninitialization obligation.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_err() && status != RPC_E_CHANGED_MODE {
            return Err(Error::from_hresult(status));
        }
        let owns_com = status.is_ok();
        // SAFETY: initialize MF before constructing any transform or samples.
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            if owns_com {
                // SAFETY: balances the successful initialization above, on the same thread.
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
impl Drop for MediaRuntime {
    fn drop(&mut self) {
        // SAFETY: owned MF startup; the encoder declares this field last so native objects drop first.
        let _ = unsafe { MFShutdown() };
        if self.owns_com {
            // SAFETY: same creating thread enforced by the Rc marker.
            unsafe { CoUninitialize() };
        }
    }
}

/// Thread-bound synchronous encoder. Baseline profile forbids B-picture reordering.
pub struct VideoEncoder {
    transform: IMFTransform,
    output_buffer: Option<IMFMediaBuffer>,
    width: u32,
    height: u32,
    fps: u32,
    nv12: Vec<u8>,
    sequence: Option<Vec<u8>>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    last_pts: Option<u64>,
    finished: bool,
    _runtime: MediaRuntime,
}

impl VideoEncoder {
    /// Bitrate is expressed in bits per second. Only even, bounded output dimensions are accepted.
    pub fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self> {
        if width < 16
            || height < 16
            || width > 3840
            || height > 2160
            || width % 2 != 0
            || height % 2 != 0
            || !(1..=60).contains(&fps)
            || !(64_000..=50_000_000).contains(&bitrate)
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let runtime = MediaRuntime::new()?;
        // SAFETY: COM/MF are initialized and all references remain owned on this thread.
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CMSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)? };
        let codec: ICodecAPI = transform.cast()?;
        // SAFETY: UInt32 variants contain no borrowed pointer or allocation. Static codec options
        // are set before media negotiation. Baseline plus zero B pictures keeps PTS and DTS equal.
        unsafe {
            codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &uint_variant(0))?;
            codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &uint_variant(bitrate))?;
            codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &uint_variant(fps * 2))?;
            codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &uint_variant(0))?;
        }
        // SAFETY: media types hold only validated integer attributes and known GUIDs. The H.264 MFT
        // requires its output type before its NV12 input type.
        unsafe {
            let output = MFCreateMediaType()?;
            set_video_type(&output, &MFVideoFormat_H264, width, height, fps)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, 66)?;
            transform.SetOutputType(0, &output, 0)?;
            let input = MFCreateMediaType()?;
            set_video_type(&input, &MFVideoFormat_NV12, width, height, fps)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;
            input.SetUINT32(&MF_MT_SAMPLE_SIZE, width * height * 3 / 2)?;
            input.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
            input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            transform.SetInputType(0, &input, 0)?;
            if let Ok(attributes) = transform.GetAttributes() {
                // This is a latency hint, not a claim of hardware acceleration.
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        let mut encoder = Self {
            transform,
            output_buffer: None,
            width,
            height,
            fps,
            nv12: vec![0; width as usize * height as usize * 3 / 2],
            sequence: None,
            sps: Vec::new(),
            pps: Vec::new(),
            last_pts: None,
            finished: false,
            _runtime: runtime,
        };
        encoder.read_sequence_type();
        Ok(encoder)
    }

    pub fn sequence_header(&self) -> Option<Vec<u8>> {
        self.sequence.clone()
    }

    /// Request an IDR on the next input frame, for a freshly connected output.
    pub fn request_keyframe(&self) -> Result<()> {
        if self.finished {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let codec: ICodecAPI = self.transform.cast()?;
        // SAFETY: owned synchronous transform; the scalar request is copied by the codec.
        unsafe { codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &uint_variant(1)) }
    }

    /// Encode exact-output-size, top-down BGRA. Row padding is allowed.
    pub fn encode_bgra(
        &mut self,
        pixels: &[u8],
        stride: usize,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        self.encode_pixels(pixels, self.width, self.height, stride, pts_ns)
    }

    /// Fit an arbitrary captured desktop into the output canvas without changing its aspect ratio.
    pub fn encode_frame(
        &mut self,
        frame: &CapturedVideo,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        self.encode_pixels(&frame.bgra, frame.width, frame.height, frame.stride, pts_ns)
    }

    fn encode_pixels(
        &mut self,
        pixels: &[u8],
        source_width: u32,
        source_height: u32,
        stride: usize,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        if self.finished
            || self
                .last_pts
                .is_some_and(|previous| pts_ns / 100 <= previous / 100)
            || pts_ns / 100 > i64::MAX as u64
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        bgra_to_nv12(
            pixels,
            source_width,
            source_height,
            stride,
            self.width,
            self.height,
            &mut self.nv12,
        )?;
        // SAFETY: MF owns allocated storage. The lock is copied then released before submitting
        // the sample; no borrowed application pixels or mapped pointer can escape to the encoder.
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(self.nv12.len() as u32)?;
            let mut pointer = std::ptr::null_mut();
            buffer.Lock(&mut pointer, None, None)?;
            if pointer.is_null() {
                let _ = buffer.Unlock();
                return Err(Error::from_hresult(E_FAIL));
            }
            std::ptr::copy_nonoverlapping(self.nv12.as_ptr(), pointer, self.nv12.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.nv12.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((pts_ns / 100) as i64)?;
            sample.SetSampleDuration((10_000_000 / self.fps) as i64)?;
            sample
        };
        let mut output = Vec::new();
        // SAFETY: synchronous transform owns/reference-counts the sample until consumed.
        match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            Ok(()) => {}
            Err(error) if error.code() == MF_E_NOTACCEPTING => {
                output.extend(self.collect_output()?);
                // SAFETY: same valid sample and stream; the previous output was drained once.
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
            }
            Err(error) => return Err(error),
        }
        self.last_pts = Some(pts_ns);
        output.extend(self.collect_output()?);
        Ok(output)
    }

    pub fn finish(&mut self) -> Result<Vec<EncodedVideo>> {
        if self.finished {
            return Ok(Vec::new());
        }
        self.finished = true;
        // SAFETY: synchronous end-of-stream and drain messages for this initialized transform.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let output = self.collect_output()?;
        // SAFETY: all pending output was drained before notifying end of streaming.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0)?
        };
        Ok(output)
    }

    fn collect_output(&mut self) -> Result<Vec<EncodedVideo>> {
        let mut frames = Vec::new();
        // A bounded encoder drain prevents a defective transform from trapping the session forever.
        for _ in 0..256 {
            // SAFETY: stream zero is configured. Allocate caller storage only when requested by MFT.
            let sample = unsafe {
                let info = self.transform.GetOutputStreamInfo(0)?;
                if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
                    let required = if info.cbSize == 0 {
                        self.width * self.height * 2
                    } else {
                        info.cbSize
                    };
                    let available = self
                        .output_buffer
                        .as_ref()
                        .map(|buffer| buffer.GetMaxLength())
                        .transpose()?
                        .unwrap_or(0);
                    if available < required {
                        self.output_buffer = Some(MFCreateAlignedMemoryBuffer(
                            required,
                            info.cbAlignment.saturating_sub(1),
                        )?);
                    }
                    let sample = MFCreateSample()?;
                    let buffer = self
                        .output_buffer
                        .as_ref()
                        .ok_or_else(|| Error::from_hresult(E_FAIL))?;
                    // Previous output bytes were copied into an owned Vec and its sample dropped.
                    // Reuse native output storage instead of allocating a frame-sized buffer twice
                    // per input frame (including the NEED_MORE_INPUT probe).
                    buffer.SetCurrentLength(0)?;
                    sample.AddBuffer(buffer)?;
                    Some(sample)
                } else {
                    None
                }
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            }];
            let mut status = 0;
            // SAFETY: initialized output slots. Both COM ownership slots are extracted on every path,
            // including errors, because generated Windows bindings use ManuallyDrop here.
            let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
            // SAFETY: each field is taken once and never used again in the output structure.
            let sample = unsafe { ManuallyDrop::take(&mut buffers[0].pSample) };
            // SAFETY: likewise release any events returned by the transform, even on failure.
            drop(unsafe { ManuallyDrop::take(&mut buffers[0].pEvents) });
            match result {
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(frames),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // SAFETY: accept the encoder's currently advertised H.264 output type.
                    unsafe {
                        let available = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &available, 0)?;
                    }
                    self.read_sequence_type();
                    continue;
                }
                Err(error) => return Err(error),
                Ok(()) => {}
            }
            let Some(sample) = sample else {
                continue;
            };
            // SAFETY: output sample is owned; ConvertToContiguousBuffer gives valid locked bytes.
            let (bytes, pts_ns, clean) = unsafe {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut pointer = std::ptr::null_mut();
                let mut length = 0;
                buffer.Lock(&mut pointer, None, Some(&mut length))?;
                if pointer.is_null() && length != 0 {
                    let _ = buffer.Unlock();
                    return Err(Error::from_hresult(E_FAIL));
                }
                let bytes = if length == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(pointer, length as usize).to_vec()
                };
                buffer.Unlock()?;
                let time = sample.GetSampleTime()?;
                if time < 0 {
                    return Err(Error::new(
                        E_FAIL,
                        "H.264 encoder produced a negative timestamp",
                    ));
                }
                (
                    bytes,
                    time as u64 * 100,
                    sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0,
                )
            };
            if bytes.is_empty() {
                continue;
            }
            let units = annex_b_units(&bytes);
            if units.is_empty() {
                return Err(Error::new(
                    E_FAIL,
                    "H.264 encoder did not produce Annex B output",
                ));
            }
            self.update_sequence(&units);
            let mut data = Vec::with_capacity(bytes.len());
            let mut keyframe = clean;
            for unit in units {
                if unit.is_empty() {
                    continue;
                }
                keyframe |= unit[0] & 31 == 5;
                data.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                data.extend_from_slice(unit);
            }
            frames.push(EncodedVideo {
                data,
                pts_ns,
                keyframe,
            });
        }
        Err(Error::new(
            E_FAIL,
            "H.264 output drain exceeded its safety bound",
        ))
    }

    fn read_sequence_type(&mut self) {
        // SAFETY: bounded attribute read, with storage sized from the native blob size query.
        let bytes = unsafe {
            let Ok(media_type) = self.transform.GetOutputCurrentType(0) else {
                return;
            };
            let Ok(size) = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else {
                return;
            };
            if size > 64 * 1024 {
                return;
            }
            let mut bytes = vec![0; size as usize];
            if media_type
                .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut bytes, None)
                .is_err()
            {
                return;
            }
            bytes
        };
        self.update_sequence(&annex_b_units(&bytes));
    }

    fn update_sequence(&mut self, units: &[&[u8]]) {
        for unit in units {
            match unit.first().map(|value| value & 31) {
                Some(7) => self.sps = unit.to_vec(),
                Some(8) => self.pps = unit.to_vec(),
                _ => {}
            }
        }
        if self.sps.len() >= 4
            && !self.pps.is_empty()
            && self.sps.len() <= u16::MAX as usize
            && self.pps.len() <= u16::MAX as usize
        {
            let mut config = vec![1, self.sps[1], self.sps[2], self.sps[3], 0xff, 0xe1];
            config.extend_from_slice(&(self.sps.len() as u16).to_be_bytes());
            config.extend_from_slice(&self.sps);
            config.push(1);
            config.extend_from_slice(&(self.pps.len() as u16).to_be_bytes());
            config.extend_from_slice(&self.pps);
            self.sequence = Some(config);
        }
    }
}

fn uint_variant(value: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
                ..Default::default()
            }),
        },
    }
}

// SAFETY: caller initializes MF and supplies an owned media type and validated dimensions.
unsafe fn set_video_type(
    media_type: &IMFMediaType,
    subtype: &windows::core::GUID,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<()> {
    // SAFETY: fixed GUID keys and scalar values; no borrowed storage is retained.
    unsafe {
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media_type.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?;
        // BGRA conversion below uses limited-range BT.709, matching these explicit color attributes.
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, 2)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, 5)?;
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, 1)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, 2)?;
    }
    Ok(())
}

fn annex_b_units(bytes: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let prefix = if bytes[i..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if bytes[i..].starts_with(&[0, 0, 1]) {
            3
        } else {
            i += 1;
            continue;
        };
        starts.push((i, i + prefix));
        i += prefix;
    }
    starts
        .iter()
        .enumerate()
        .filter_map(|(index, (_, start))| {
            let end = starts.get(index + 1).map_or(bytes.len(), |next| next.0);
            (*start < end).then_some(&bytes[*start..end])
        })
        .collect()
}

/// Aspect-preserving nearest-neighbor fit and limited-range BT.709 conversion.
fn bgra_to_nv12(
    pixels: &[u8],
    source_width: u32,
    source_height: u32,
    stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<()> {
    let needed = stride
        .checked_mul(source_height as usize)
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    if source_width == 0
        || source_height == 0
        || source_width > 16384
        || source_height > 16384
        || stride < source_width as usize * 4
        || pixels.len() < needed
        || width % 2 != 0
        || height % 2 != 0
        || out.len() != width as usize * height as usize * 3 / 2
    {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let (fit_width, fit_height) =
        if width as u64 * source_height as u64 <= height as u64 * source_width as u64 {
            (
                width,
                (source_height as u64 * width as u64 / source_width as u64) as u32,
            )
        } else {
            (
                (source_width as u64 * height as u64 / source_height as u64) as u32,
                height,
            )
        };
    let fit_width = fit_width.max(1);
    let fit_height = fit_height.max(1);
    let left = (width - fit_width) / 2;
    let top = (height - fit_height) / 2;
    let rgb = |x: u32, y: u32| -> (i32, i32, i32) {
        if x < left || y < top || x >= left + fit_width || y >= top + fit_height {
            return (0, 0, 0);
        }
        let sx = ((x - left) as u64 * source_width as u64 / fit_width as u64) as usize;
        let sy = ((y - top) as u64 * source_height as u64 / fit_height as u64) as usize;
        let offset = sy * stride + sx * 4;
        (
            pixels[offset + 2] as i32,
            pixels[offset + 1] as i32,
            pixels[offset] as i32,
        )
    };
    let plane = width as usize * height as usize;
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let mut colors = (0, 0, 0);
            for dy in 0..2 {
                for dx in 0..2 {
                    let (r, g, b) = rgb(x + dx, y + dy);
                    out[(y + dy) as usize * width as usize + (x + dx) as usize] =
                        (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8)).clamp(16, 235) as u8;
                    colors.0 += r;
                    colors.1 += g;
                    colors.2 += b;
                }
            }
            let (r, g, b) = (colors.0 / 4, colors.1 / 4, colors.2 / 4);
            let index = plane + (y / 2) as usize * width as usize + x as usize;
            out[index] = (128 + ((-26 * r - 87 * g + 112 * b + 128) >> 8)).clamp(16, 240) as u8;
            out[index + 1] = (128 + ((112 * r - 102 * g - 10 * b + 128) >> 8)).clamp(16, 240) as u8;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_conversion_validates_and_letterboxes() {
        let pixels = [0, 0, 255, 255, 0, 0, 255, 255];
        let mut nv12 = vec![0; 24];
        bgra_to_nv12(&pixels, 2, 1, 8, 4, 4, &mut nv12).unwrap();
        assert_eq!(&nv12[0..4], &[16; 4]);
        assert!(nv12[4..12].iter().all(|value| *value > 16));
        assert!(bgra_to_nv12(&pixels[..4], 2, 1, 8, 4, 4, &mut nv12).is_err());
    }

    #[test]
    fn software_encoder_produces_timestamped_avcc_and_parameter_sets() {
        let mut encoder = VideoEncoder::new(320, 180, 30, 500_000).unwrap();
        let mut pixels = vec![0; 320 * 180 * 4];
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[32, 64, 192, 255]);
        }
        let mut frames = Vec::new();
        for frame in 0..12 {
            frames.extend(
                encoder
                    .encode_bgra(&pixels, 320 * 4, frame * 1_000_000_000 / 30)
                    .unwrap(),
            );
        }
        frames.extend(encoder.finish().unwrap());
        assert_eq!(
            frames.len(),
            12,
            "drain must preserve every submitted frame"
        );
        assert!(frames[0].keyframe);
        assert!(
            frames
                .windows(2)
                .all(|pair| pair[0].pts_ns < pair[1].pts_ns)
        );
        for frame in &frames {
            assert!(frame.data.len() > 5);
            let size = u32::from_be_bytes(frame.data[..4].try_into().unwrap()) as usize;
            assert!(size > 0 && size + 4 <= frame.data.len());
        }
        let config = encoder
            .sequence_header()
            .expect("encoder must supply SPS and PPS");
        assert_eq!(&config[..2], &[1, 66]);
        assert!(
            encoder
                .encode_bgra(&pixels, 320 * 4, 1_000_000_000)
                .is_err()
        );
        assert!(encoder.finish().unwrap().is_empty());
    }

    #[test]
    fn keyframe_requests_and_two_second_gop_are_observable() {
        let mut encoder = VideoEncoder::new(160, 90, 10, 300_000).unwrap();
        let pixels = vec![96; 160 * 90 * 4];
        let mut frames = Vec::new();
        for frame in 0..45 {
            if frame == 7 {
                encoder.request_keyframe().unwrap();
            }
            frames.extend(
                encoder
                    .encode_bgra(&pixels, 160 * 4, frame * 100_000_000)
                    .unwrap(),
            );
        }
        frames.extend(encoder.finish().unwrap());
        assert_eq!(frames.len(), 45);
        let keyframes: Vec<_> = frames
            .iter()
            .filter(|frame| frame.keyframe)
            .map(|frame| frame.pts_ns)
            .collect();
        assert!(
            keyframes.contains(&700_000_000),
            "explicit keyframe request must affect next frame"
        );
        assert!(
            keyframes
                .windows(2)
                .all(|pair| pair[1] - pair[0] <= 2_000_000_000)
        );
        assert!(4_400_000_000 - keyframes.last().unwrap() < 2_000_000_000);
    }

    #[test]
    fn rejected_video_inputs_leave_the_input_clock_unchanged() {
        let mut encoder = VideoEncoder::new(160, 90, 30, 300_000).unwrap();
        let pixels = vec![32; 160 * 90 * 4];
        encoder.encode_bgra(&pixels, 160 * 4, 0).unwrap();
        assert!(encoder.encode_bgra(&pixels, 160 * 4, 1).is_err());
        assert!(
            encoder
                .encode_bgra(&pixels[..20], 160 * 4, 33_333_333)
                .is_err()
        );
        let mut frames = encoder.encode_bgra(&pixels, 160 * 4, 33_333_333).unwrap();
        frames.extend(encoder.finish().unwrap());
        assert!(frames.iter().any(|frame| frame.pts_ns == 33_333_300));
    }
}
