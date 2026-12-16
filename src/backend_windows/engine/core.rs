//! A single-owner capture/codec session. Native COM objects never cross threads.
#![allow(dead_code)]
#[allow(dead_code)]
pub mod enhanced_session;
use super::{
    audio::{AacEncoder, AudioControls, AudioMixer, WasapiCapture},
    devices::{CameraCapture, DesktopCapture, NativeWindowInfo, WindowCapture},
    video_encoder::{EncodedVideo, GpuNv12Frame, GpuVideoProcessor, VideoEncoder},
};
use super::{flv, output::Output};
use super::preview::{PreviewSlot, fill_test_pattern};
use anyhow::{Context, Result, ensure};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Desktop,
    Window,
    Camera,
    Test,
    Blank,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSource {
    System,
    Microphone,
    Silence,
    Devices,
}

#[derive(Clone)]
pub struct SessionOptions {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate: u32,
    pub display_device: Option<String>,
    pub window_target: Option<NativeWindowInfo>,
    pub camera_device: Option<String>,
    pub source: Source,
    pub audio: AudioSource,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub audio_controls: AudioControls,
    pub server: Option<String>,
    // Intentionally no Debug implementation: credentials must never appear in diagnostics.
    pub key: String,
    pub recording: Option<PathBuf>,
    pub seconds: Option<u32>,
}
impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
            video_bitrate: 4_000_000,
            display_device: None,
            window_target: None,
            camera_device: None,
            source: Source::Desktop,
            audio: AudioSource::System,
            input_device: None,
            output_device: None,
            audio_controls: AudioControls::default(),
            server: None,
            key: String::new(),
            recording: None,
            seconds: None,
        }
    }
}
impl SessionOptions {
    pub fn validate(&self) -> Result<()> {
        self.audio_controls.validate()?;
        ensure!(
            self.width >= 320
                && self.width <= 3840
                && self.height >= 180
                && self.height <= 2160
                && self.width % 2 == 0
                && self.height % 2 == 0,
            "Size must be even and within 320x180 through 3840x2160"
        );
        ensure!((64_000..=50_000_000).contains(&self.video_bitrate), "Video bitrate must be within 64000-50000000 bits per second");
        ensure!(matches!(self.fps, 15 | 30 | 60), "FPS must be 15, 30 or 60");
        ensure!(
            self.seconds.is_none_or(|n| (1..=86400).contains(&n)),
            "Duration must be 1-86400 seconds"
        );
        ensure!(
            self.server.is_some() || self.recording.is_some(),
            "Choose an RTMP destination or an FLV recording path"
        );
        if let Some(server) = &self.server {
            ensure!(
                !self.key.trim().is_empty(),
                "A stream key is required for RTMP"
            );
            // The key belongs in its separate field, never embedded into a URL or diagnostic.
            ensure!(
                !server.contains(['?', '#', '@']),
                "RTMP server must not contain credentials, query or fragment"
            );
            super::rtmp::parse_url(server)
                .map_err(|_| anyhow::anyhow!("Invalid RTMP server URL"))?;
        }
        if let Some(path) = &self.recording {
            ensure!(
                path.extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("flv") || s.eq_ignore_ascii_case("mp4")),
                "Recording filename must end in .flv or .mp4"
            );
            ensure!(
                !path.exists(),
                "Recording already exists; choose a new filename"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SessionStatus {
    pub running: bool,
    pub video_frames: u64,
    pub audio_packets: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    #[serde(skip)]
    pub audio_peaks: [[f32; 2]; 2],
    #[serde(skip)]
    pub mix_peak: f32,
}
pub struct Session {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<SessionStatus>>,
    worker: Option<JoinHandle<()>>,
    preview: Option<Arc<PreviewSlot>>,
    audio_controls: Arc<Mutex<AudioControls>>,
}
impl Session {
    pub fn start(options: SessionOptions) -> Result<Self> {
        Self::start_internal(options, false)
    }
    pub fn start_with_preview(options: SessionOptions) -> Result<Self> {
        Self::start_internal(options, true)
    }
    fn start_internal(mut options: SessionOptions, with_preview: bool) -> Result<Self> {
        // Match the shared RTMP transport's wire normalization before validation or redaction.
        options.key = options.key.trim().to_owned();
        options.validate()?;
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(SessionStatus {
            running: true,
            ..Default::default()
        }));
        let audio_controls = Arc::new(Mutex::new(options.audio_controls));
        let worker_controls = audio_controls.clone();
        let worker_stop = stop.clone();
        let worker_status = status.clone();
        let preview = with_preview.then(|| Arc::new(PreviewSlot::default()));
        let worker_preview = preview.clone();
        let worker = thread::Builder::new()
            .name("windows-live".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_session(&options, &worker_stop, &worker_status, &worker_controls, worker_preview.as_deref())
                }));
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(format!("{error:#}")),
                    Err(_) => Some("Native media session panicked".into()),
                };
                let mut state = worker_status.lock().unwrap_or_else(|p| p.into_inner());
                state.running = false;
                state.audio_peaks = [[0.0; 2]; 2];
                state.mix_peak = 0.0;
                // MFT/server errors can quote rejected inputs; redact secrets before publishing a status.
                state.error = error.map(|text| {
                    if options.key.is_empty() {
                        text
                    } else {
                        text.replace(&options.key, "[redacted]")
                    }
                });
            })?;
        Ok(Self {
            stop,
            status,
            worker: Some(worker),
            audio_controls,
            preview,
        })
    }
    pub fn preview_snapshot(&self, after: u64) -> Option<(Arc<platform_windows::CapturedVideo>, u64)> {
        self.preview.as_ref()?.wait_newer(after, Duration::ZERO)
    }
    pub fn status(&self) -> SessionStatus {
        self.status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
    pub fn set_audio_controls(&self, controls: AudioControls) -> Result<()> {
        controls.validate()?;
        *self.audio_controls.lock().unwrap_or_else(|p| p.into_inner()) = controls;
        Ok(())
    }
    pub fn take_audio_peaks(&self) -> ([[f32; 2]; 2], f32) {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        (std::mem::take(&mut status.audio_peaks), std::mem::take(&mut status.mix_peak))
    }
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.request_stop();
        self.join();
    }
}

fn run_session(
    options: &SessionOptions,
    stop: &AtomicBool,
    status: &Mutex<SessionStatus>,
    controls: &Mutex<AudioControls>,
    preview: Option<&PreviewSlot>,
) -> Result<()> {
    let mut capture = if options.source == Source::Desktop {
        Some(DesktopCapture::for_display(options.display_device.as_deref()).context("Desktop capture unavailable")?)
    } else {
        None
    };
    let mut window_capture = if options.source == Source::Window {
        let target = options
            .window_target
            .as_ref()
            .context("Window source requires a target window")?;
        Some(WindowCapture::new(target).context("Window capture unavailable")?)
    } else {
        None
    };
    let mut camera_capture = if options.source == Source::Camera {
        Some(CameraCapture::open(options.camera_device.as_deref()).context("Camera capture unavailable")?)
    } else {
        None
    };
    let mut encoder = VideoEncoder::new_with_capture(
        options.width,
        options.height,
        options.fps,
        options.video_bitrate,
        capture.as_ref(),
    )
    .context("H.264 encoder unavailable")?;
    log::info!(
        "Windows video encoder: {} (hardware={})",
        encoder.encoder_name(),
        encoder.is_hardware()
    );
    let mut gpu_processor = if encoder.is_hardware() {
        capture
            .as_ref()
            .and_then(|c| GpuVideoProcessor::for_desktop_capture(c, options.width, options.height).ok())
    } else {
        None
    };
    let mut aac = AacEncoder::new(128_000).context("AAC encoder unavailable")?;
    let mut audio = match options.audio {
        AudioSource::Silence | AudioSource::Devices => None,
        AudioSource::System => Some(WasapiCapture::new(true).context("System audio unavailable")?),
        AudioSource::Microphone => {
            Some(WasapiCapture::new(false).context("Microphone unavailable")?)
        }
    };
    let mut devices = [None, None];
    if options.audio == AudioSource::Devices {
        if let Some(id) = &options.input_device {
            devices[0] = Some(WasapiCapture::for_device(false, Some(id)).context("Selected input unavailable")?);
        }
        if let Some(id) = &options.output_device {
            devices[1] = Some(WasapiCapture::for_device(true, Some(id)).context("Selected output unavailable")?);
        }
    }
    let stream_info = flv::StreamInfo {
        width: options.width,
        height: options.height,
        fps: options.fps,
        video_kbps: options.video_bitrate / 1000,
        audio_kbps: 128,
        hevc: false,
    };
    let mut output = Output::open(
        options.recording.as_deref(),
        options.server.as_deref(),
        &options.key,
        &stream_info,
    )?;
    output.write(&flv::metadata_packet(&stream_info))?;
    output.write(&flv::audio_sequence_header())?;
    let audio_origin_ns = platform_windows::audio_clock_ns()?;
    let mut mixer = AudioMixer::new(audio_origin_ns);
    mixer.set_voice_processing(true);
    let origin = Instant::now();
    let mut next_tick = 0u64;
    let mut samples = 0u64;
    let mut video_header = false;
    let mut latest_desktop = None;
    let mut latest_nv12: Option<GpuNv12Frame> = None;
    let mut preview_tick = None;
    let mut test_frame = vec![0u8; options.width as usize * options.height as usize * 4];

    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Acquire)
            && !options
                .seconds
                .is_some_and(|s| origin.elapsed() >= Duration::from_secs(s.into()))
        {
            // Only copy controls under the lock; native polling/encoding never holds it.
            mixer.set_controls(*controls.lock().unwrap_or_else(|p| p.into_inner()))?;
            let elapsed = origin.elapsed();
            let tick = (elapsed.as_nanos() * options.fps as u128 / 1_000_000_000) as u64;
            if tick >= next_tick {
                next_tick = tick + 1; // Skip missed ticks rather than accumulating latency or duplicating catch-up work.
                let pts_ns = elapsed.as_nanos() as u64;
                let encoded = if let Some(capture) = &mut capture {
                    if let Some(processor) = &mut gpu_processor {
                        if let Some(gpu_frame) = capture.capture_gpu_frame()? {
                            let nv12 = processor.process_gpu_frame(&gpu_frame, capture.rotation_degrees())?;
                            latest_nv12 = Some(nv12);
                            if let Some(preview) = preview {
                                if let Ok(cpu_frame) = capture.readback_gpu_frame(&gpu_frame) {
                                    preview.publish(Arc::new(cpu_frame));
                                }
                            }
                        }
                        latest_nv12
                            .as_ref()
                            .map(|frame| encoder.encode_gpu_nv12(frame, pts_ns))
                            .transpose()?
                            .unwrap_or_default()
                    } else {
                        if let Some(frame) = capture.capture()? {
                            let frame = Arc::new(frame);
                            if let Some(preview) = preview { preview.publish(frame.clone()); }
                            latest_desktop = Some(frame);
                        }
                        // Desktop duplication emits only changes. Repeat the last owned image
                        // on the output clock so static desktops still produce a continuous stream.
                        latest_desktop
                            .as_ref()
                            .map(|frame| encoder.encode_frame(frame, pts_ns))
                            .transpose()?
                            .unwrap_or_default()
                    }
                } else if let Some(win) = &mut window_capture {
                    if let Some(frame) = win.capture()? {
                        let frame = Arc::new(frame);
                        if let Some(preview) = preview { preview.publish(frame.clone()); }
                        latest_desktop = Some(frame);
                    }
                    latest_desktop
                        .as_ref()
                        .map(|frame| encoder.encode_frame(frame, pts_ns))
                        .transpose()?
                        .unwrap_or_default()
                } else if let Some(cam) = &mut camera_capture {
                    if let Some(frame) = cam.capture()? {
                        let frame = Arc::new(frame);
                        if let Some(preview) = preview { preview.publish(frame.clone()); }
                        latest_desktop = Some(frame);
                    }
                    latest_desktop
                        .as_ref()
                        .map(|frame| encoder.encode_frame(frame, pts_ns))
                        .transpose()?
                        .unwrap_or_default()
                } else {
                    // Moving bars make frozen/incorrect timestamps visible in decoded test media.
                    if options.source == Source::Test {
                        fill_test_pattern(&mut test_frame, options.width, tick);
                    }
                    if let Some(preview) = preview {
                        let current = pts_ns / 100_000_000;
                        if preview_tick != Some(current) {
                            preview.publish(Arc::new(platform_windows::CapturedVideo {
                                width: options.width, height: options.height, stride: options.width as usize * 4,
                                bgra: test_frame.clone(),
                            }));
                            preview_tick = Some(current);
                        }
                    }
                    encoder.encode_bgra(&test_frame, options.width as usize * 4, pts_ns)?
                };
                write_video(&mut output, &encoder, encoded, &mut video_header, status)?;
            }
            if let Some(audio) = &mut audio {
                for mut packet in audio.poll_timed()? {
                    ensure!(
                        !packet.timestamp_error,
                        "Audio device returned an invalid timestamp; restart capture"
                    );
                    ensure!(
                        packet.qpc_ns
                            <= platform_windows::audio_clock_ns()?.saturating_add(100_000_000),
                        "Audio timestamp is ahead of the session clock"
                    );
                    let (gap, skip) = audio_alignment(
                        audio_origin_ns,
                        packet.qpc_ns,
                        packet.samples.len() / 2,
                        samples,
                    );
                    fill_silence(
                        samples.saturating_add(gap),
                        &mut samples,
                        &mut aac,
                        &mut output,
                        status,
                    )?;
                    mixer.process_source(if options.audio == AudioSource::Microphone { 0 } else { 1 }, &mut packet.samples[skip * 2..]);
                    write_pcm(
                        &packet.samples[skip * 2..],
                        &mut samples,
                        &mut aac,
                        &mut output,
                        status,
                    )?;
                }
            }
            for (source, device) in devices.iter_mut().enumerate() {
                if let Some(device) = device {
                    for packet in device.poll_timed()? {
                        ensure!(!packet.timestamp_error, "Audio device returned an invalid timestamp; restart capture");
                        ensure!(packet.qpc_ns <= platform_windows::audio_clock_ns()?.saturating_add(100_000_000), "Audio timestamp is ahead of the session clock");
                        mixer.push(source, packet.qpc_ns, &packet.samples)?;
                    }
                }
            }
            // Inactive loopback endpoints may emit no packets. Keep a short grace window
            // for late packets; QPC placement trims overlaps when capture resumes.
            let target = (origin.elapsed().as_nanos() * 48000 / 1_000_000_000) as u64;
            let target = if options.audio == AudioSource::Silence {
                target
            } else {
                target.saturating_sub(2400)
            };
            if options.audio == AudioSource::Devices {
                write_mix(target, &mut mixer, &mut samples, &mut aac, &mut output, status)?;
            } else {
                fill_silence(target, &mut samples, &mut aac, &mut output, status)?;
            }
            let peaks = mixer.take_peaks();
            let mix_peak = mixer.take_mix_peak();
            {
                let mut state = status.lock().unwrap_or_else(|p| p.into_inner());
                state.mix_peak = state.mix_peak.max(mix_peak);
                for source in 0..2 {
                    for channel in 0..2 {
                        state.audio_peaks[source][channel] = state.audio_peaks[source][channel].max(peaks[source][channel]);
                    }
                }
            }
            status.lock().unwrap_or_else(|p| p.into_inner()).elapsed_ms =
                elapsed.as_millis() as u64;
            thread::sleep(Duration::from_millis(2));
        }
        let target = (origin.elapsed().as_nanos() * 48000 / 1_000_000_000) as u64;
        if options.audio == AudioSource::Devices {
            write_mix(target, &mut mixer, &mut samples, &mut aac, &mut output, status)?;
        } else {
            fill_silence(target, &mut samples, &mut aac, &mut output, status)?;
        }
        let tail = encoder.finish()?;
        write_video(&mut output, &encoder, tail, &mut video_header, status)?;
        for packet in aac.finish()? {
            output.write(&flv::audio_frame_track(
                &packet.data,
                (packet.pts_ns / 1_000_000) as u32,
                0,
            ))?;
            status
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .audio_packets += 1;
        }
        let state = status.lock().unwrap_or_else(|p| p.into_inner());
        ensure!(state.video_frames > 0, "No captured video was encoded");
        ensure!(state.audio_packets > 0, "No audio was encoded");
        Ok(())
    })();
    // Preserve and flush the local recording even after acquisition/encoding/network failure.
    let finish = output.finish();
    result.and(finish)
}
/// Return silence to insert and overlapping input frames to trim on the session clock.
fn audio_alignment(origin_ns: u64, packet_ns: u64, frames: usize, emitted: u64) -> (u64, usize) {
    let start = (i128::from(packet_ns) - i128::from(origin_ns)) * 48000 / 1_000_000_000;
    let emitted = i128::from(emitted);
    let gap = (start - emitted).max(0) as u64;
    let skip = (emitted - start).max(0).min(frames as i128) as usize;
    (gap, skip)
}
fn write_pcm(
    pcm: &[f32],
    samples: &mut u64,
    aac: &mut AacEncoder,
    output: &mut Output,
    status: &Mutex<SessionStatus>,
) -> Result<()> {
    if pcm.is_empty() {
        return Ok(());
    }
    let pts = *samples * 1_000_000_000 / 48000;
    for packet in aac.encode(pcm, pts)? {
        output.write(&flv::audio_frame_track(
            &packet.data,
            (packet.pts_ns / 1_000_000) as u32,
            0,
        ))?;
        status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .audio_packets += 1;
    }
    *samples += pcm.len() as u64 / 2;
    Ok(())
}
fn write_mix(
    target: u64,
    mixer: &mut AudioMixer,
    samples: &mut u64,
    aac: &mut AacEncoder,
    output: &mut Output,
    status: &Mutex<SessionStatus>,
) -> Result<()> {
    while *samples < target {
        let pcm = mixer.take((target - *samples).min(4800) as usize);
        write_pcm(&pcm, samples, aac, output, status)?;
    }
    Ok(())
}
fn fill_silence(
    target: u64,
    samples: &mut u64,
    aac: &mut AacEncoder,
    output: &mut Output,
    status: &Mutex<SessionStatus>,
) -> Result<()> {
    let silence = [0f32; 4800 * 2];
    while *samples < target {
        let count = (target - *samples).min(4800) as usize;
        write_pcm(&silence[..count * 2], samples, aac, output, status)?;
    }
    Ok(())
}

fn write_video(
    output: &mut Output,
    encoder: &VideoEncoder,
    frames: Vec<EncodedVideo>,
    header: &mut bool,
    status: &Mutex<SessionStatus>,
) -> Result<()> {
    if !frames.is_empty() && !*header {
        let config = encoder
            .sequence_header()
            .context("H.264 encoder emitted video without codec configuration")?;
        output.write(&flv::video_sequence_header_track(&config, false, 0))?;
        *header = true;
    }
    for frame in frames {
        let packet = flv::video_frame_track(
            frame.data.len(),
            frame.keyframe,
            (frame.pts_ns / 1_000_000) as u32,
            0,
            false,
            0,
            |dst| {
                dst.extend_from_slice(&frame.data);
                true
            },
        )
        .context("Encoded frame exceeds FLV payload limit")?;
        output.write(&packet)?;
        status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .video_frames += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_preview_shares_recording_frames_and_retains_ownership() {
        let directory = tempfile::tempdir().unwrap();
        let options = SessionOptions {
            width: 320, height: 180, source: Source::Test, audio: AudioSource::Silence,
            recording: Some(directory.path().join("preview.flv")), seconds: Some(1), ..Default::default()
        };
        let mut session = Session::start_with_preview(options).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let frame = loop {
            if let Some((frame, _)) = session.preview_snapshot(0) { break frame; }
            assert!(Instant::now() < deadline, "No preview frame from recording");
            thread::sleep(Duration::from_millis(10));
        };
        session.join();
        assert!(session.status().error.is_none());
        assert_eq!((frame.width, frame.height, frame.stride), (320, 180, 1280));
        assert_eq!(frame.bgra.len(), 320 * 180 * 4);
        assert_eq!(frame.bgra[3], 255);
    }
    #[test]
    fn recording_metadata_reports_the_selected_video_bitrate() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("selected-bitrate.flv");
        let options = SessionOptions {
            width: 320,
            height: 180,
            video_bitrate: 12_000_000,
            source: Source::Test,
            audio: AudioSource::Silence,
            recording: Some(path.clone()),
            seconds: Some(1),
            ..Default::default()
        };
        let mut session = Session::start(options).unwrap();
        session.join();
        assert!(session.status().error.is_none());
        let bytes = std::fs::read(path).unwrap();
        let name = b"videodatarate";
        let value = bytes.windows(name.len()).position(|field| field == name).unwrap() + name.len();
        assert_eq!(bytes[value], 0, "Expected an AMF number");
        assert_eq!(f64::from_be_bytes(bytes[value + 1..value + 9].try_into().unwrap()), 12_000.0);
    }
    #[test]
    fn selectable_quality_accepts_native_resolution_and_validates_bitrate() {
        let mut options = SessionOptions {
            width: 2560,
            height: 1440,
            video_bitrate: 12_000_000,
            server: Some("rtmp://localhost/live".into()),
            key: "secret".into(),
            ..Default::default()
        };
        assert!(options.validate().is_ok());
        for bitrate in [0, 63_999, 50_000_001] {
            options.video_bitrate = bitrate;
            assert!(options.validate().is_err());
        }
        let defaults = SessionOptions::default();
        assert_eq!((defaults.width, defaults.height, defaults.fps, defaults.video_bitrate), (1280, 720, 30, 4_000_000));
    }
    #[test]
    fn stop_joins_the_owner_and_flushes_native_codec_output() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stopped.flv");
        let options = SessionOptions {
            width: 320,
            height: 180,
            source: Source::Test,
            audio: AudioSource::Silence,
            recording: Some(path.clone()),
            seconds: Some(10),
            ..Default::default()
        };
        let mut session = Session::start(options).unwrap();
        assert!(session.preview_snapshot(0).is_none(), "Legacy sessions do not enable preview implicitly");
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.status().video_frames < 3
            && session.status().running
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(10));
        }
        let before = session.status();
        let mut controls = AudioControls::default();
        controls.sources[0].gain = 0.5;
        controls.sources[1].muted = true;
        session.set_audio_controls(controls).unwrap();
        let mut invalid = controls;
        invalid.sources[1].gain = -1.0;
        assert!(session.set_audio_controls(invalid).is_err());
        assert_eq!(*session.audio_controls.lock().unwrap(), controls);
        assert!(session.status().elapsed_ms >= before.elapsed_ms);
        session.request_stop();
        session.join();
        assert_eq!(session.take_audio_peaks(), ([[0.0; 2]; 2], 0.0));
        let state = session.status();
        assert!(!state.running);
        assert!(state.error.is_none(), "{:?}", state.error);
        assert!(state.video_frames >= 3);
        assert!(state.audio_packets > 0);
        assert!(state.elapsed_ms < 5000);
        assert!(std::fs::metadata(path).unwrap().len() > 100);
    }
    #[test]
    fn timed_audio_fills_gaps_and_trims_data_already_replaced_by_silence() {
        assert_eq!(
            audio_alignment(1_000_000_000, 1_010_000_000, 480, 0),
            (480, 0)
        );
        assert_eq!(
            audio_alignment(1_000_000_000, 1_010_000_000, 480, 720),
            (0, 240)
        );
        assert_eq!(
            audio_alignment(1_000_000_000, 990_000_000, 960, 0),
            (0, 480)
        );
        assert_eq!(
            audio_alignment(1_000_000_000, 990_000_000, 480, 960),
            (0, 480)
        );
    }
    #[test]
    fn selected_devices_off_still_finishes_a_recording_with_aac() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("devices-off.flv");
        let options = SessionOptions {
            width: 320,
            height: 180,
            source: Source::Test,
            audio: AudioSource::Devices,
            recording: Some(path.clone()),
            seconds: Some(1),
            ..Default::default()
        };
        let mut session = Session::start(options).unwrap();
        session.join();
        let state = session.status();
        assert!(state.error.is_none(), "{:?}", state.error);
        assert!(state.video_frames > 0 && state.audio_packets > 0);
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..3], b"FLV");
    }
    #[test]
    fn rejects_invalid_options_before_starting_devices_or_creating_files() {
        let mut options = SessionOptions::default();
        assert!(options.validate().is_err());
        options.server = Some("rtmp://localhost/live".into());
        assert!(options.validate().is_err());
        options.key = "secret".into();
        assert!(options.validate().is_ok());
        for size in [(0, 720), (321, 720), (1920, 1081), (4096, 2160)] {
            options.width = size.0;
            options.height = size.1;
            assert!(options.validate().is_err());
        }
        options.width = 1280;
        options.height = 720;
        options.server = Some("rtmp://user@localhost/live".into());
        assert!(options.validate().is_err());
    }
}
