//! Thread-bound Windows audio capture and AAC-LC encoding.
//!
//! WASAPI performs shared-mode format conversion to 48 kHz stereo float PCM.
//! The Microsoft AAC MFT consumes signed 16-bit PCM and emits raw access units.
use std::{collections::VecDeque, marker::PhantomData, mem::ManuallyDrop, rc::Rc};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Media::{Audio::*, MediaFoundation::*, Multimedia::WAVE_FORMAT_IEEE_FLOAT},
        System::{
            Com::*,
            Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
    },
    core::{Error, Interface, PCWSTR, PWSTR, Result},
};

#[derive(Clone, Debug)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub input: bool,
    pub is_default: bool,
}

fn take_audio_string(value: PWSTR) -> Result<String> {
    // SAFETY: callers supply a null-terminated string allocated by a Windows
    // endpoint/property API. The allocation is released even if UTF-16 decoding fails.
    unsafe {
        let result = value.to_string().map_err(|_| Error::from_hresult(E_FAIL));
        CoTaskMemFree(Some(value.0.cast()));
        result
    }
}

pub fn audio_devices() -> Result<Vec<AudioDeviceInfo>> {
    let _runtime = AudioRuntime::new(false)?;
    // SAFETY: COM lives until after the enumerator, property stores and devices drop.
    // Every API-allocated string and PROPVARIANT is explicitly released.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
        let mut result = Vec::new();
        for (flow, input) in [(eCapture, true), (eRender, false)] {
            let default = enumerator.GetDefaultAudioEndpoint(flow, eConsole)
                .and_then(|device| take_audio_string(device.GetId()?)).ok();
            let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for index in 0..devices.GetCount()? {
                let device = devices.Item(index)?;
                let id = take_audio_string(device.GetId()?)?;
                let name = (|| -> Result<String> {
                    let store = device.OpenPropertyStore(STGM_READ)?;
                    let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
                    let result = PropVariantToStringAlloc(&value).and_then(take_audio_string);
                    let _ = PropVariantClear(&mut value);
                    result
                })().unwrap_or_else(|_| format!("Audio device {}", index + 1));
                result.push(AudioDeviceInfo { is_default: default.as_ref() == Some(&id), id, name, input });
            }
        }
        Ok(result)
    }
}

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AAC_AUDIO_SPECIFIC_CONFIG: [u8; 2] = [0x11, 0x90];
const CHANNELS: usize = 2;
const AAC_FRAMES: usize = 1024;

/// An AAC raw access unit, without ADTS or FLV framing.
#[derive(Clone, Debug)]
pub struct EncodedAudio {
    pub data: Vec<u8>,
    pub pts_ns: u64,
}

/// One acquired WASAPI packet. QPC uses the same nanosecond epoch as audio_clock_ns().
/// Render-loopback timestamps can lead the current clock by endpoint scheduling latency.
#[derive(Clone, Debug)]
pub struct CapturedAudio {
    pub samples: Vec<f32>,
    pub position_frames: u64,
    pub qpc_ns: u64,
    pub discontinuity: bool,
    pub timestamp_error: bool,
}

pub fn audio_clock_ns() -> Result<u64> {
    let (mut ticks, mut frequency) = (0, 0);
    // SAFETY: valid writable scalar outputs are supplied to both QPC functions.
    unsafe {
        QueryPerformanceCounter(&mut ticks)?;
        QueryPerformanceFrequency(&mut frequency)?;
    }
    if ticks < 0 || frequency <= 0 {
        return Err(Error::new(E_FAIL, "Invalid Windows performance counter"));
    }
    Ok((ticks as u128 * 1_000_000_000 / frequency as u128) as u64)
}

/// Each owner stays on its creating thread, including COM teardown.
struct AudioRuntime {
    uninitialize: bool,
    media_foundation: bool,
    _thread: PhantomData<Rc<()>>,
}

impl AudioRuntime {
    fn new(media_foundation: bool) -> Result<Self> {
        // SAFETY: initialized and uninitialized on this thread; existing STA ownership is retained.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let uninitialize = status.is_ok();
        if status != RPC_E_CHANGED_MODE {
            status.ok()?;
        }
        let mut runtime = Self {
            uninitialize,
            media_foundation: false,
            _thread: PhantomData,
        };
        if media_foundation {
            // SAFETY: matching shutdown is owned by this thread-bound guard, after its MFT fields.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
            runtime.media_foundation = true;
        }
        Ok(runtime)
    }
}

impl Drop for AudioRuntime {
    fn drop(&mut self) {
        // SAFETY: only successful initialization calls owned by this guard are balanced here.
        unsafe {
            if self.media_foundation {
                let _ = MFShutdown();
            }
            if self.uninitialize {
                CoUninitialize();
            }
        }
    }
}

/// Polling capture of the default render endpoint (loopback) or default microphone.
/// No background thread is hidden by this object; create, poll and drop it on one thread.
pub struct WasapiCapture {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    _runtime: AudioRuntime,
}

impl WasapiCapture {
    pub fn new(loopback: bool) -> Result<Self> {
        Self::for_device(loopback, None)
    }

    pub fn for_device(loopback: bool, id: Option<&str>) -> Result<Self> {
        let runtime = AudioRuntime::new(false)?;
        // SAFETY: COM is initialized, typed interfaces own every returned reference, and the
        // format descriptor remains valid throughout initialization.
        let (capture, client) = unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let flow = if loopback { eRender } else { eCapture };
            let device = if let Some(id) = id {
                let wide: Vec<_> = id.encode_utf16().chain(Some(0)).collect();
                enumerator.GetDevice(PCWSTR(wide.as_ptr()))?
            } else {
                enumerator.GetDefaultAudioEndpoint(flow, eConsole)?
            };
            if device.GetState()? != DEVICE_STATE_ACTIVE || device.cast::<IMMEndpoint>()?.GetDataFlow()? != flow {
                return Err(Error::new(E_INVALIDARG, "Selected audio device is inactive or has the wrong direction"));
            }
            let client: IAudioClient = device.Activate(CLSCTX_INPROC_SERVER, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
                nChannels: CHANNELS as u16,
                nSamplesPerSec: AUDIO_SAMPLE_RATE,
                nAvgBytesPerSec: AUDIO_SAMPLE_RATE * CHANNELS as u32 * 4,
                nBlockAlign: CHANNELS as u16 * 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                | if loopback {
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                } else {
                    0
                };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            (capture, client)
        };
        Ok(Self {
            capture,
            client,
            _runtime: runtime,
        })
    }

    /// Return currently buffered interleaved stereo frames. Empty means no packet is ready.
    /// A device error is propagated; missing audio is never reported as successful capture.
    pub fn poll(&mut self) -> Result<Vec<f32>> {
        Ok(self
            .poll_timed()?
            .into_iter()
            .flat_map(|packet| packet.samples)
            .collect())
    }

    /// Preserve capture timing so a session can fill silent gaps and trim overlapping packets.
    pub fn poll_timed(&mut self) -> Result<Vec<CapturedAudio>> {
        let mut packets = Vec::new();
        let mut total = 0;
        // SAFETY: this object is thread-bound, uses the negotiated float format, and every
        // successful GetBuffer is paired with ReleaseBuffer before returning or looping.
        unsafe {
            while self.capture.GetNextPacketSize()? != 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                let (mut position_frames, mut qpc) = (0, 0);
                self.capture.GetBuffer(
                    &mut data,
                    &mut frames,
                    &mut flags,
                    Some(&mut position_frames),
                    Some(&mut qpc),
                )?;
                let count = frames as usize * CHANNELS;
                // Bound a single poll to one second, including unexpectedly large device packets.
                if count > AUDIO_SAMPLE_RATE as usize * CHANNELS
                    || total + count > AUDIO_SAMPLE_RATE as usize * CHANNELS
                {
                    self.capture.ReleaseBuffer(frames)?;
                    return Err(Error::new(
                        E_FAIL,
                        "WASAPI capture exceeded one second of buffered audio",
                    ));
                }
                let mut samples = vec![0.0; count];
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                    if data.is_null() && count != 0 {
                        self.capture.ReleaseBuffer(frames)?;
                        return Err(Error::new(E_FAIL, "WASAPI returned a null audio buffer"));
                    }
                    if count != 0 {
                        // Copy bytes into aligned owned storage; no native buffer outlives ReleaseBuffer.
                        std::ptr::copy_nonoverlapping(data, samples.as_mut_ptr().cast(), count * 4);
                    }
                }
                self.capture.ReleaseBuffer(frames)?;
                total += count;
                packets.push(CapturedAudio {
                    samples,
                    position_frames,
                    qpc_ns: qpc.saturating_mul(100),
                    discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
                    timestamp_error: flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0,
                });
            }
        }
        Ok(packets)
    }
}

impl Drop for WasapiCapture {
    fn drop(&mut self) {
        // SAFETY: this client was started on the current thread and remains alive until field drop.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Synchronous AAC-LC encoder. The first input timestamp anchors a sample-count clock;
/// subsequent chunks are contiguous PCM regardless of polling packet boundaries.
pub struct AacEncoder {
    transform: IMFTransform,
    pending: VecDeque<f32>,
    origin_ns: Option<u64>,
    submitted_frames: u64,
    finished: bool,
    _runtime: AudioRuntime,
}

impl AacEncoder {
    pub fn new(bitrate: u32) -> Result<Self> {
        if !matches!(bitrate, 96_000 | 128_000 | 160_000 | 192_000) {
            return Err(Error::new(
                E_INVALIDARG,
                "AAC bitrate must be 96000, 128000, 160000 or 192000 bps",
            ));
        }
        let runtime = AudioRuntime::new(true)?;
        // SAFETY: COM/MF are initialized; the typed MFT owns no borrowed memory.
        let transform: IMFTransform = unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let output = MFCreateMediaType()?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            output.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            output.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            output.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_SAMPLE_RATE)?;
            output.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate / 8)?;
            output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            output.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
            transform.SetOutputType(0, &output, 0)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_SAMPLE_RATE)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, CHANNELS as u32 * 2)?;
            input.SetUINT32(
                &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                AUDIO_SAMPLE_RATE * CHANNELS as u32 * 2,
            )?;
            transform.SetInputType(0, &input, 0)?;
            // Verify that the negotiated codec configuration actually matches the muxer header.
            let media_type = transform.GetOutputCurrentType(0)?;
            let mut configuration = vec![0; media_type.GetBlobSize(&MF_MT_USER_DATA)? as usize];
            media_type.GetBlob(&MF_MT_USER_DATA, &mut configuration, None)?;
            if configuration.len() < 14 || configuration[12..] != AAC_AUDIO_SPECIFIC_CONFIG {
                return Err(Error::new(
                    E_FAIL,
                    "AAC encoder negotiated an unsupported AudioSpecificConfig",
                ));
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            transform
        };
        Ok(Self {
            transform,
            pending: VecDeque::with_capacity(AAC_FRAMES * CHANNELS),
            origin_ns: None,
            submitted_frames: 0,
            finished: false,
            _runtime: runtime,
        })
    }

    pub fn audio_specific_config(&self) -> [u8; 2] {
        AAC_AUDIO_SPECIFIC_CONFIG
    }

    pub fn encode(&mut self, stereo: &[f32], pts_ns: u64) -> Result<Vec<EncodedAudio>> {
        if self.finished
            || stereo.len() % CHANNELS != 0
            || stereo.len() > AUDIO_SAMPLE_RATE as usize * CHANNELS
        {
            return Err(Error::new(
                E_INVALIDARG,
                "Invalid AAC input or encoder already finished",
            ));
        }
        if stereo.is_empty() {
            return Ok(Vec::new());
        }
        self.origin_ns.get_or_insert(pts_ns);
        self.pending.extend(stereo.iter().copied());
        let mut packets = Vec::new();
        while self.pending.len() >= AAC_FRAMES * CHANNELS {
            packets.extend(self.submit_block()?);
        }
        Ok(packets)
    }

    fn submit_block(&mut self) -> Result<Vec<EncodedAudio>> {
        let mut pcm = Vec::with_capacity(AAC_FRAMES * CHANNELS * 2);
        for _ in 0..AAC_FRAMES * CHANNELS {
            let value = self.pending.pop_front().unwrap_or(0.0);
            let value = if value.is_finite() {
                value.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            pcm.extend_from_slice(&((value * 32767.0).round() as i16).to_le_bytes());
        }
        let sample = pcm_sample(&pcm)?;
        let start = self.submitted_frames;
        let end = start + AAC_FRAMES as u64;
        let origin = self.origin_ns.unwrap_or(0) / 100;
        // SAFETY: the sample owns its buffer; nonzero duration and sample count clock meet AAC MFT requirements.
        unsafe {
            sample
                .SetSampleTime((origin + start * 10_000_000 / AUDIO_SAMPLE_RATE as u64) as i64)?;
            sample.SetSampleDuration(
                ((end * 10_000_000 / AUDIO_SAMPLE_RATE as u64)
                    - (start * 10_000_000 / AUDIO_SAMPLE_RATE as u64)) as i64,
            )?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.submitted_frames = end;
        self.receive()
    }

    fn receive(&mut self) -> Result<Vec<EncodedAudio>> {
        let mut packets = Vec::new();
        loop {
            // SAFETY: an owned output sample and writable status slots are valid throughout ProcessOutput.
            let (status, sample) = unsafe {
                let info = self.transform.GetOutputStreamInfo(0)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(8192))?)?;
                let mut output = MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(sample)),
                    ..Default::default()
                };
                let mut flags = 0;
                let status =
                    self.transform
                        .ProcessOutput(0, std::slice::from_mut(&mut output), &mut flags);
                // MFT_OUTPUT_DATA_BUFFER has ManuallyDrop COM fields; release each exactly once on all paths.
                let sample = ManuallyDrop::take(&mut output.pSample);
                drop(ManuallyDrop::take(&mut output.pEvents));
                (status, sample)
            };
            if status
                .as_ref()
                .is_err_and(|error| error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT)
            {
                break;
            }
            status?;
            let sample = sample
                .ok_or_else(|| Error::new(E_FAIL, "AAC encoder returned no output sample"))?;
            // SAFETY: the output sample owns its contiguous buffer, and bytes are copied before unlocking.
            let (data, pts_ns) = unsafe {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut pointer, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut pointer, None, Some(&mut length))?;
                let data = if length == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(pointer, length as usize).to_vec()
                };
                buffer.Unlock()?;
                (data, sample.GetSampleTime()?.max(0) as u64 * 100)
            };
            if !data.is_empty() {
                packets.push(EncodedAudio { data, pts_ns });
            }
        }
        Ok(packets)
    }

    /// Pad a partial frame, flush native lookahead with two silent blocks, then drain.
    /// Lookahead-only packets are excluded using the original input duration. AAC stores
    /// complete 1024-frame access units, so the retained final packet has <21.34 ms padding.
    pub fn finish(&mut self) -> Result<Vec<EncodedAudio>> {
        if self.finished {
            return Ok(Vec::new());
        }
        let mut packets = Vec::new();
        let input_frames = self.submitted_frames + (self.pending.len() / CHANNELS) as u64;
        let input_end_ns =
            self.origin_ns.unwrap_or(0) + input_frames * 1_000_000_000 / AUDIO_SAMPLE_RATE as u64;
        if !self.pending.is_empty() {
            self.pending.resize(AAC_FRAMES * CHANNELS, 0.0);
            packets.extend(self.submit_block()?);
        }
        if input_frames != 0 {
            // The Microsoft AAC encoder requires more than one input frame to produce
            // a short stream; drain alone discards incomplete codec lookahead.
            for _ in 0..2 {
                self.pending.resize(AAC_FRAMES * CHANNELS, 0.0);
                packets.extend(self.submit_block()?);
            }
        }
        // SAFETY: no more input will be submitted after this ordered end-of-stream/drain transition.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        self.finished = true;
        packets.extend(self.receive()?);
        // Native sample times have 100 ns precision; compare in that same unit so
        // rounding a frame boundary cannot retain an extra lookahead packet.
        packets.retain(|packet| packet.pts_ns / 100 < input_end_ns / 100);
        Ok(packets)
    }
}

fn pcm_sample(bytes: &[u8]) -> Result<IMFSample> {
    // SAFETY: the new owned buffer is at least bytes.len(); copy completes before unlock and attachment.
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut pointer = std::ptr::null_mut();
        buffer.Lock(&mut pointer, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires active Windows audio devices and microphone permissions"]
    fn enumerates_and_opens_selected_audio_endpoints() {
        let devices = super::audio_devices().unwrap();
        assert!(!devices.is_empty());
        for device in devices {
            assert!(!device.id.is_empty() && !device.name.is_empty());
            println!("{}: {} (default={})", if device.input { "Input" } else { "Output" }, device.name, device.is_default);
            let mut capture = super::WasapiCapture::for_device(!device.input, Some(&device.id)).unwrap();
            capture.poll_timed().unwrap();
            assert!(super::WasapiCapture::for_device(device.input, Some(&device.id)).is_err());
        }
        assert!(super::WasapiCapture::for_device(false, Some("missing-endpoint")).is_err());
    }
    use super::*;

    #[test]
    fn aac_encodes_real_access_units_on_a_sample_count_clock() {
        let mut encoder = AacEncoder::new(160_000).expect("native AAC encoder");
        assert_eq!(encoder.audio_specific_config(), [0x11, 0x90]);
        let input: Vec<f32> = (0..48_000)
            .flat_map(|n| {
                let sample = (n as f32 * std::f32::consts::TAU * 440.0 / 48_000.0).sin() * 0.2;
                [sample, sample]
            })
            .collect();
        let mut packets = Vec::new();
        for chunk in input.chunks(137 * CHANNELS) {
            packets.extend(encoder.encode(chunk, 0).unwrap());
        }
        packets.extend(encoder.finish().unwrap());
        assert!(
            packets.len() >= 46 && packets.len() <= 49,
            "{} packets",
            packets.len()
        );
        assert!(packets.iter().all(|packet| !packet.data.is_empty()));
        assert!(
            packets
                .windows(2)
                .all(|pair| pair[0].pts_ns < pair[1].pts_ns)
        );
        assert!(encoder.finish().unwrap().is_empty());
        assert!(encoder.encode(&[0.0; 2], 0).is_err());
    }

    #[test]
    fn aac_rejects_invalid_input_without_consuming_its_clock() {
        assert!(AacEncoder::new(123).is_err());
        let mut encoder = AacEncoder::new(128_000).unwrap();
        assert!(encoder.encode(&[0.0], 0).is_err());
        assert!(encoder.encode(&vec![0.0; 96_002], 0).is_err());
        assert!(encoder.origin_ns.is_none());
        assert!(encoder.pending.is_empty());
        let mut packets = encoder.encode(&[0.0; 2048], 1_000_000_000).unwrap();
        packets.extend(encoder.finish().unwrap());
        assert!(!packets.is_empty());
        assert!(packets[0].pts_ns >= 1_000_000_000);
    }

    #[test]
    fn aac_short_input_latency() {
        for frames in [1usize, 1023, 1024, 1025, 2048, 3072, 4097, 5120] {
            let mut encoder = AacEncoder::new(128_000).unwrap();
            let mut packets = encoder
                .encode(&vec![0.1; frames * CHANNELS], 1_000_000_000)
                .unwrap();
            packets.extend(encoder.finish().unwrap());
            assert_eq!(
                packets.len(),
                frames.div_ceil(AAC_FRAMES),
                "short AAC input must retain its last frame"
            );
            assert!(packets.iter().all(|packet| packet.pts_ns >= 1_000_000_000));
        }
    }

    #[test]
    #[ignore = "requires a live Windows audio endpoint; run explicitly on the target machine"]
    fn wasapi_default_endpoints_provide_timed_capture() {
        for loopback in [true, false] {
            let mut capture = WasapiCapture::new(loopback).expect("default audio endpoint");
            let mut count = 0;
            for _ in 0..10 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                for packet in capture.poll_timed().unwrap() {
                    assert_eq!(packet.samples.len() % CHANNELS, 0);
                    assert!(packet.samples.iter().all(|sample| sample.is_finite()));
                    assert!(
                        !packet.timestamp_error,
                        "endpoint reported invalid QPC timing"
                    );
                    let now = audio_clock_ns().unwrap();
                    assert!(
                        packet.qpc_ns <= now + 1_000_000_000,
                        "loopback={loopback}, capture_qpc={}, current_qpc={now}, delta_ns={}",
                        packet.qpc_ns,
                        packet.qpc_ns as i128 - now as i128
                    );
                    count += packet.samples.len() / CHANNELS;
                }
            }
            println!("loopback={loopback}: acquired {count} real endpoint frames");
        }
    }
}
