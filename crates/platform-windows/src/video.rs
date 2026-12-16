//! Functional software H.264 baseline using the Windows Media Foundation encoder.
//! Desktop readback and BGRA-to-NV12 conversion use CPU memory; hardware encode is not claimed.
use super::desktop::CapturedVideo;
use std::{marker::PhantomData, mem::ManuallyDrop, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Graphics::Direct3D11::ID3D11Texture2D,
        Graphics::Direct3D11::ID3D11Device,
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

/// Supported video codec families for Windows Media Foundation encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodecKind {
    H264,
    Hevc,
    Av1,
}

impl VideoCodecKind {
    fn mf_subtype(self) -> windows::core::GUID {
        match self {
            Self::H264 => MFVideoFormat_H264,
            Self::Hevc => MFVideoFormat_HEVC,
            Self::Av1 => MFVideoFormat_AV1,
        }
    }
}

/// Discovered video encoder transform capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoEncoderInfo {
    pub name: String,
    pub hardware: bool,
    pub codec: VideoCodecKind,
}

/// Lists available hardware encoders for `codec`, plus the software H.264 fallback when `H264`.
pub fn available_encoders_for(codec: VideoCodecKind) -> Result<Vec<VideoEncoderInfo>> {
    let _runtime = MediaRuntime::new()?;
    let mut encoders = enumerate_hardware_activates(codec)?
        .into_iter()
        .map(|(name, _)| VideoEncoderInfo {
            name,
            hardware: true,
            codec,
        })
        .collect::<Vec<_>>();
    if codec == VideoCodecKind::H264 {
        encoders.push(VideoEncoderInfo {
            name: "Microsoft H.264 Software Encoder".to_string(),
            hardware: false,
            codec: VideoCodecKind::H264,
        });
    }
    Ok(encoders)
}

/// Lists available H.264 hardware encoders followed by the built-in software encoder.
pub fn available_video_encoders() -> Result<Vec<VideoEncoderInfo>> {
    available_encoders_for(VideoCodecKind::H264)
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

/// Thread-bound H.264 encoder supporting both software and D3D11-backed hardware MFTs.
pub struct VideoEncoder {
    transform: IMFTransform,
    event_generator: Option<IMFMediaEventGenerator>,
    _device_manager: Option<IMFDXGIDeviceManager>,
    output_buffer: Option<IMFMediaBuffer>,
    width: u32,
    height: u32,
    fps: u32,
    hardware: bool,
    encoder_name: String,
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
    /// Uses the built-in software H.264 encoder.
    pub fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self> {
        Self::new_internal(width, height, fps, bitrate, VideoCodecKind::H264, None)
    }

    /// Creates an encoder that prefers a D3D11 hardware H.264 MFT (NVENC, QSV, AMF) sharing
    /// `capture`'s D3D11 device, falling back to software H.264 if unavailable.
    pub fn new_with_capture(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        capture: Option<&crate::desktop::DesktopCapture>,
    ) -> Result<Self> {
        Self::new_internal(
            width,
            height,
            fps,
            bitrate,
            VideoCodecKind::H264,
            capture.map(|c| c.device()),
        )
    }

    /// Creates an encoder for `codec` (H.264, HEVC, or AV1) on `device`.
    /// Falls back to software H.264 only when `codec == VideoCodecKind::H264`.
    pub fn new_for_codec(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        codec: VideoCodecKind,
        device: Option<&ID3D11Device>,
    ) -> Result<Self> {
        Self::new_internal(width, height, fps, bitrate, codec, device)
    }

    /// Creates an encoder that prefers a D3D11 hardware H.264 MFT (NVENC, QSV, AMF) on `device`
    /// and falls back to the software encoder if no hardware MFT can be initialized.
    pub fn new_with_device(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        device: Option<&ID3D11Device>,
    ) -> Result<Self> {
        Self::new_internal(width, height, fps, bitrate, VideoCodecKind::H264, device)
    }

    fn new_internal(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        codec: VideoCodecKind,
        device: Option<&ID3D11Device>,
    ) -> Result<Self> {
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
        if let Some(d3d11_device) = device {
            if let Ok(activates) = enumerate_hardware_activates(codec) {
                for (name, activate) in activates {
                    if let Ok((transform, event_generator, device_manager)) =
                        init_hardware_transform(&activate, d3d11_device, width, height, fps, bitrate, codec)
                    {
                        let mut encoder = Self {
                            transform,
                            event_generator,
                            _device_manager: Some(device_manager),
                            output_buffer: None,
                            width,
                            height,
                            fps,
                            hardware: true,
                            encoder_name: name,
                            nv12: Vec::new(),
                            sequence: None,
                            sps: Vec::new(),
                            pps: Vec::new(),
                            last_pts: None,
                            finished: false,
                            _runtime: runtime,
                        };
                        encoder.read_sequence_type();
                        return Ok(encoder);
                    }
                    // SAFETY: release unused activate state on failed MFT probe.
                    let _ = unsafe { activate.ShutdownObject() };
                }
            }
        }
        if codec != VideoCodecKind::H264 {
            return Err(Error::new(
                E_FAIL,
                "Requested hardware codec (HEVC/AV1) has no available hardware MFT",
            ));
        }

        // SAFETY: COM/MF are initialized and all references remain owned on this thread.
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CMSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)? };
        configure_codec_transform(&transform, width, height, fps, bitrate, VideoCodecKind::H264)?;
        let mut encoder = Self {
            transform,
            event_generator: None,
            _device_manager: None,
            output_buffer: None,
            width,
            height,
            fps,
            hardware: false,
            encoder_name: "Microsoft H.264 Software Encoder".to_string(),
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

    pub fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub fn encoder_name(&self) -> &str {
        &self.encoder_name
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

    /// Encode a `GpuNv12Frame` directly through Media Foundation without CPU pixel readback.
    pub fn encode_gpu_nv12(
        &mut self,
        frame: &crate::gpu_processor::GpuNv12Frame,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        self.encode_nv12_texture(&frame.0, pts_ns)
    }

    /// Encode a GPU-resident `NV12` `ID3D11Texture2D` directly through Media Foundation
    /// without CPU pixel readback.
    pub fn encode_nv12_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        self.validate_pts(pts_ns)?;
        // SAFETY: `texture` is a valid D3D11 texture; `MFCreateDXGISurfaceBuffer` retains
        // a COM reference on it for the lifetime of the sample.
        let sample = unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            let length = if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
                buf2d.GetContiguousLength()?
            } else {
                self.width * self.height * 3 / 2
            };
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime((pts_ns / 100) as i64)?;
            sample.SetSampleDuration((10_000_000 / self.fps) as i64)?;
            sample
        };
        self.submit_sample(&sample, pts_ns)
    }

    fn validate_pts(&self, pts_ns: u64) -> Result<()> {
        if self.finished
            || self
                .last_pts
                .is_some_and(|previous| pts_ns / 100 <= previous / 100)
            || pts_ns / 100 > i64::MAX as u64
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok(())
    }

    fn encode_pixels(
        &mut self,
        pixels: &[u8],
        source_width: u32,
        source_height: u32,
        stride: usize,
        pts_ns: u64,
    ) -> Result<Vec<EncodedVideo>> {
        self.validate_pts(pts_ns)?;
        if self.nv12.is_empty() {
            self.nv12
                .resize(self.width as usize * self.height as usize * 3 / 2, 0);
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
        self.submit_sample(&sample, pts_ns)
    }

    fn submit_sample(&mut self, sample: &IMFSample, pts_ns: u64) -> Result<Vec<EncodedVideo>> {
        let mut output = Vec::new();
        if self.event_generator.is_some() {
            // Asynchronous hardware MFTs require waiting for METransformNeedInput before ProcessInput.
            for _ in 0..512 {
                let event = {
                    let generator = self
                        .event_generator
                        .as_ref()
                        .ok_or_else(|| Error::from_hresult(E_FAIL))?;
                    // SAFETY: valid IMFMediaEventGenerator; blocking wait until the MFT requests input or emits output.
                    unsafe { generator.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))? }
                };
                // SAFETY: valid IMFMediaEvent returned by GetEvent.
                let event_type = unsafe { event.GetType()? };
                match event_type {
                    x if x == METransformNeedInput.0 as u32 => {
                        // SAFETY: MFT just signaled METransformNeedInput for stream 0.
                        unsafe { self.transform.ProcessInput(0, sample, 0)? };
                        self.last_pts = Some(pts_ns);
                        self.drain_async_nonblocking(&mut output)?;
                        return Ok(output);
                    }
                    x if x == METransformHaveOutput.0 as u32 => {
                        output.extend(self.collect_single_output()?);
                    }
                    _ => {}
                }
            }
            return Err(Error::new(
                E_FAIL,
                "Async hardware encoder did not request input within bound",
            ));
        }

        // SAFETY: synchronous transform owns/reference-counts the sample until consumed.
        match unsafe { self.transform.ProcessInput(0, sample, 0) } {
            Ok(()) => {}
            Err(error) if error.code() == MF_E_NOTACCEPTING => {
                output.extend(self.collect_output()?);
                // SAFETY: same valid sample and stream; the previous output was drained once.
                unsafe { self.transform.ProcessInput(0, sample, 0)? };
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
        // SAFETY: end-of-stream and drain messages for this initialized transform.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let mut output = Vec::new();
        if self.event_generator.is_some() {
            for _ in 0..512 {
                let event = {
                    let generator = self
                        .event_generator
                        .as_ref()
                        .ok_or_else(|| Error::from_hresult(E_FAIL))?;
                    // SAFETY: valid IMFMediaEventGenerator; wait for remaining output or drain complete.
                    unsafe { generator.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))? }
                };
                // SAFETY: valid IMFMediaEvent returned by GetEvent.
                let event_type = unsafe { event.GetType()? };
                match event_type {
                    x if x == METransformHaveOutput.0 as u32 => {
                        output.extend(self.collect_single_output()?);
                    }
                    x if x == METransformDrainComplete.0 as u32 => break,
                    _ => {}
                }
            }
        } else {
            output = self.collect_output()?;
        }
        // SAFETY: all pending output was drained before notifying end of streaming.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0)?
        };
        Ok(output)
    }

    fn drain_async_nonblocking(&mut self, output: &mut Vec<EncodedVideo>) -> Result<()> {
        for _ in 0..64 {
            let event = {
                let generator = self
                    .event_generator
                    .as_ref()
                    .ok_or_else(|| Error::from_hresult(E_FAIL))?;
                // SAFETY: non-blocking poll using MF_EVENT_FLAG_NO_WAIT.
                match unsafe { generator.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                    Ok(event) => event,
                    Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(error) => return Err(error),
                }
            };
            // SAFETY: valid IMFMediaEvent.
            let event_type = unsafe { event.GetType()? };
            if event_type == METransformHaveOutput.0 as u32 {
                output.extend(self.collect_single_output()?);
            }
        }
        Ok(())
    }

    fn collect_single_output(&mut self) -> Result<Vec<EncodedVideo>> {
        self.collect_output_bounded(1)
    }

    fn collect_output(&mut self) -> Result<Vec<EncodedVideo>> {
        self.collect_output_bounded(256)
    }

    fn collect_output_bounded(&mut self, max_iterations: usize) -> Result<Vec<EncodedVideo>> {
        let mut frames = Vec::new();
        // A bounded encoder drain prevents a defective transform from trapping the session forever.
        for _ in 0..max_iterations {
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
        if max_iterations == 1 {
            return Ok(frames);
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

fn enumerate_hardware_activates(codec: VideoCodecKind) -> Result<Vec<(String, IMFActivate)>> {
    let output_type = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: codec.mf_subtype(),
    };
    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MF is initialized by the caller; `activates_ptr` is freed via CoTaskMemFree below.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output_type),
            &mut activates_ptr,
            &mut count,
        )?;
    }
    let mut result = Vec::new();
    if !activates_ptr.is_null() && count > 0 {
        // SAFETY: MFTEnumEx allocated `count` Option<IMFActivate> slots with CoTaskMemAlloc.
        let slice = unsafe { std::slice::from_raw_parts_mut(activates_ptr, count as usize) };
        for slot in slice {
            if let Some(activate) = slot.take() {
                let name = activate_friendly_name(&activate)
                    .unwrap_or_else(|| "Hardware H.264 Encoder".to_string());
                result.push((name, activate));
            }
        }
        // SAFETY: every slot was moved out above; free the CoTaskMemAlloc array itself.
        unsafe { CoTaskMemFree(Some(activates_ptr as *const _)) };
    }
    Ok(result)
}

fn activate_friendly_name(activate: &IMFActivate) -> Option<String> {
    // SAFETY: valid IMFActivate; length query followed by exact-sized UTF-16 buffer.
    unsafe {
        let length = activate
            .GetStringLength(&MFT_FRIENDLY_NAME_Attribute)
            .ok()?;
        let mut buf = vec![0u16; length as usize + 1];
        let mut written = 0u32;
        activate
            .GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, Some(&mut written))
            .ok()?;
        let end = (written as usize).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

fn init_hardware_transform(
    activate: &IMFActivate,
    d3d11_device: &ID3D11Device,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    codec: VideoCodecKind,
) -> Result<(
    IMFTransform,
    Option<IMFMediaEventGenerator>,
    IMFDXGIDeviceManager,
)> {
    // SAFETY: MF and COM are initialized on this thread; `activate` produces an IMFTransform.
    let transform: IMFTransform = unsafe { activate.ActivateObject()? };
    let mut is_async = false;
    // SAFETY: read transform attributes and unlock asynchronous MFTs when required.
    unsafe {
        if let Ok(attributes) = transform.GetAttributes() {
            if attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                is_async = true;
            }
        }
    }
    let mut reset_token = 0u32;
    let mut device_manager = None;
    // SAFETY: valid D3D11 device reference; MFCreateDXGIDeviceManager creates an owned manager.
    unsafe {
        MFCreateDXGIDeviceManager(&mut reset_token, &mut device_manager)?;
        let device_manager = device_manager.ok_or_else(|| Error::from_hresult(E_FAIL))?;
        device_manager.ResetDevice(d3d11_device, reset_token)?;
        transform.ProcessMessage(
            MFT_MESSAGE_SET_D3D_MANAGER,
            device_manager.as_raw() as usize,
        )?;
        configure_codec_transform(&transform, width, height, fps, bitrate, codec)?;
        let event_generator = if is_async {
            Some(transform.cast::<IMFMediaEventGenerator>()?)
        } else {
            None
        };
        Ok((transform, event_generator, device_manager))
    }
}

fn configure_codec_transform(
    transform: &IMFTransform,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    codec: VideoCodecKind,
) -> Result<()> {
    if let Ok(codec_api) = transform.cast::<ICodecAPI>() {
        // SAFETY: UInt32 variants contain no borrowed pointer or allocation. Static codec options
        // are set before media negotiation.
        unsafe {
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &uint_variant(0));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &uint_variant(bitrate));
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &uint_variant(fps * 2));
            if codec == VideoCodecKind::H264 {
                let _ = codec_api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &uint_variant(0));
            }
        }
    }
    // SAFETY: media types hold only validated integer attributes and known GUIDs.
    // MFTs require output type before NV12 input type.
    unsafe {
        let output = MFCreateMediaType()?;
        set_video_type(&output, &codec.mf_subtype(), width, height, fps)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        if codec == VideoCodecKind::H264 {
            let _ = output.SetUINT32(&MF_MT_MPEG2_PROFILE, 66);
        }
        transform.SetOutputType(0, &output, 0)?;
        let input = MFCreateMediaType()?;
        set_video_type(&input, &MFVideoFormat_NV12, width, height, fps)?;
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width)?;
        input.SetUINT32(&MF_MT_SAMPLE_SIZE, width * height * 3 / 2)?;
        input.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        transform.SetInputType(0, &input, 0)?;
        if let Ok(attributes) = transform.GetAttributes() {
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
        }
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
    }
    Ok(())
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

    #[test]
    fn enumerates_encoders_and_encodes_d3d11_nv12_texture() {
        use windows::Win32::Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::Common::*,
        };
        let encoders = available_video_encoders().unwrap();
        assert!(
            encoders.iter().any(|e| !e.hardware),
            "software fallback encoder must always be listed"
        );
        let _hevc = available_encoders_for(VideoCodecKind::Hevc).unwrap();
        let _av1 = available_encoders_for(VideoCodecKind::Av1).unwrap();
        let mut device = None;
        let mut context = None;
        // SAFETY: creating a local hardware D3D11 device for test validation.
        let created = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        if created.is_err() {
            // Headless environments without a hardware D3D11 adapter cannot test GPU textures.
            return;
        }
        let device = device.unwrap();
        let mut encoder =
            VideoEncoder::new_with_device(320, 180, 30, 1_000_000, Some(&device)).unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 320,
            Height: 180,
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
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
        let texture = texture.unwrap();
        let mut frames = Vec::new();
        for i in 0..5u64 {
            frames.extend(
                encoder
                    .encode_nv12_texture(&texture, i * 33_333_300)
                    .unwrap(),
            );
        }
        frames.extend(encoder.finish().unwrap());
        assert_eq!(
            frames.len(),
            5,
            "D3D11 NV12 path ({}) must produce all 5 frames",
            encoder.encoder_name()
        );
        assert!(frames[0].keyframe);
    }
}
