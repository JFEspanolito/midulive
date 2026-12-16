//! Mac-mirrored `Engine` facade for `src/common/ui/`, backed by Windows capture, D3D11/HW encode, and `compositor::compose`.
#![allow(dead_code)]
use super::{
    compositor,
    devices::{self, CameraCapture, DesktopCapture},
    enhanced::EnhancedState,
    gpu::{EncoderStatus, GpuStats, Renderer},
    output::DestState,
    sys::PixelBuffer,
};
use crate::config::{
    AudioSettings, Canvas, ChatMessage, Config, Crop, Destination, EncoderKind, Rect,
    Scene, SourceKind, TransitionSettings, TwitchAlert, VideoSettings,
};
use anyhow::Result;
use parking_lot::Mutex;
use platform_windows::CapturedVideo;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
pub struct DestStats {
    pub id: u64,
    pub state: Option<DestState>,
    pub kbps: u32,
    pub dropped_frames: u64,
    pub total_frames: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Levels {
    pub mic: (f32, f32),
    pub system: (f32, f32),
    pub master: (f32, f32),
    pub mic_live: bool,
    pub system_live: bool,
    pub mic_clipping: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasBitrate {
    pub canvas: Canvas,
    pub current: u32,
    pub target: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub render_fps: f32,
    pub streaming: bool,
    pub recording: bool,
    pub stream_secs: u64,
    pub record_secs: u64,
    pub frames_encoded: u64,
    pub frames_lagged: u64,
    pub frames_failed: u64,
    pub total_kbps: u32,
    pub dests: Vec<DestStats>,
    pub bitrates: Vec<CanvasBitrate>,
    pub record_bytes: u64,
    pub record_error: Option<String>,
    pub cpu_percent: f32,
    pub mem_mb: f32,
    pub gpu: GpuStats,
    pub encoders: Vec<EncoderStatus>,
    pub enhanced: Option<EnhancedState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameHealth {
    Missing,
    Black,
    Ok,
}

pub struct MicHandle {
    live: AtomicBool,
}

impl MicHandle {
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }
}

pub struct Mixer {
    pub mic: MicHandle,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            mic: MicHandle {
                live: AtomicBool::new(false),
            },
        }
    }
}

struct EngineInner {
    scene: Mutex<Scene>,
    video: Mutex<VideoSettings>,
    vertical: Mutex<Option<(u32, u32)>>,
    transition: Mutex<TransitionSettings>,
    transition_until: Mutex<Option<Instant>>,
    preview_canvases: Mutex<[bool; 2]>,
    preview_size: Mutex<[(u32, u32); 2]>,
    preview: Mutex<[Option<PixelBuffer>; 2]>,
    native_sizes: Mutex<HashMap<u64, (f32, f32)>>,
    chat_messages: Mutex<Arc<Vec<ChatMessage>>>,
    chat_highlight: Mutex<Option<crate::config::ChatHighlight>>,
    twitch_alert: Mutex<Option<TwitchAlert>>,
    audio: Mutex<AudioSettings>,
    streaming: AtomicBool,
    recording: AtomicBool,
    stream_started: Mutex<Option<Instant>>,
    record_started: Mutex<Option<Instant>>,
    record_path: Mutex<Option<PathBuf>>,
    stream_session: Mutex<Option<super::core::Session>>,
    record_session: Mutex<Option<super::core::Session>>,
    mixer: Arc<Mixer>,
    stop: AtomicBool,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<EngineInner>,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl Engine {
    pub fn new(config: &Config) -> (Self, async_channel::Receiver<()>) {
        let (preview_tx, preview_rx) = async_channel::bounded(1);
        let vertical = config
            .vertical
            .enabled
            .then_some((config.vertical.width, config.vertical.height));
        let inner = Arc::new(EngineInner {
            scene: Mutex::new(config.active_scene().clone()),
            video: Mutex::new(config.video.clone()),
            vertical: Mutex::new(vertical),
            transition: Mutex::new(config.transition),
            transition_until: Mutex::new(None),
            preview_canvases: Mutex::new([true, false]),
            preview_size: Mutex::new([(960, 540), (540, 960)]),
            preview: Mutex::new([None, None]),
            native_sizes: Mutex::new(HashMap::new()),
            chat_messages: Mutex::new(Arc::new(Vec::new())),
            chat_highlight: Mutex::new(None),
            twitch_alert: Mutex::new(None),
            audio: Mutex::new(config.audio.clone()),
            streaming: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            stream_started: Mutex::new(None),
            record_started: Mutex::new(None),
            record_path: Mutex::new(None),
            stream_session: Mutex::new(None),
            record_session: Mutex::new(None),
            mixer: Arc::new(Mixer::default()),
            stop: AtomicBool::new(false),
        });
        inner
            .mixer
            .mic
            .live
            .store(config.audio.mic_enabled && !config.audio.mic_muted, Ordering::Relaxed);

        let bg = inner.clone();
        let handle = thread::Builder::new()
            .name("windows-ui-engine".into())
            .spawn(move || run_preview_compositor(bg, preview_tx))
            .ok();

        (
            Self {
                inner,
                worker: Arc::new(Mutex::new(handle)),
            },
            preview_rx,
        )
    }

    pub fn mixer(&self) -> &Arc<Mixer> {
        &self.inner.mixer
    }

    pub fn set_chat_messages(&self, messages: Vec<ChatMessage>) {
        *self.inner.chat_messages.lock() = Arc::new(messages);
    }

    pub fn wants_chat_feed(&self) -> bool {
        let scene = self.inner.scene.lock();
        scene
            .sources
            .iter()
            .any(|s| matches!(s.kind, SourceKind::ChatFeed(_)) && s.layout(Canvas::Main).visible)
    }

    pub fn chat_messages(&self) -> Arc<Vec<ChatMessage>> {
        self.inner.chat_messages.lock().clone()
    }

    pub fn set_chat_highlight(&self, chat: Option<crate::config::ChatHighlight>) {
        *self.inner.chat_highlight.lock() = chat;
    }

    pub fn set_twitch_alert(&self, alert: Option<TwitchAlert>) {
        *self.inner.twitch_alert.lock() = alert;
    }

    pub fn set_scene(&self, scene: &Scene) {
        let changed = self.inner.scene.lock().id != scene.id;
        *self.inner.scene.lock() = scene.clone();
        if changed {
            let t = *self.inner.transition.lock();
            if t.kind != crate::config::TransitionKind::Cut && t.duration_ms > 0 {
                *self.inner.transition_until.lock() =
                    Some(Instant::now() + Duration::from_millis(u64::from(t.duration_ms)));
            } else {
                *self.inner.transition_until.lock() = None;
            }
        }
    }

    pub fn set_scenes(&self, _scenes: &[Scene]) {}

    pub fn set_source_geometry(&self, id: u64, canvas: Canvas, rect: Rect, crop: Crop) {
        let mut scene = self.inner.scene.lock();
        if let Some(source) = scene.sources.iter_mut().find(|s| s.id == id) {
            source.set_geometry(canvas, rect, crop);
        }
    }

    pub fn set_hide_notifications(&self, _on: bool) {}

    pub fn set_transition(&self, transition: TransitionSettings) {
        *self.inner.transition.lock() = transition;
    }

    pub fn in_transition(&self) -> bool {
        self.inner
            .transition_until
            .lock()
            .is_some_and(|until| Instant::now() < until)
    }

    pub fn set_video(&self, video: &VideoSettings) {
        *self.inner.video.lock() = video.clone();
    }

    pub fn set_vertical(&self, size: Option<(u32, u32)>) {
        *self.inner.vertical.lock() = size;
    }

    pub fn set_preview_canvases(&self, canvases: &[Canvas]) {
        *self.inner.preview_canvases.lock() = [
            canvases.contains(&Canvas::Main),
            canvases.contains(&Canvas::Vertical),
        ];
    }

    pub fn restart_capture(&self, _kind: &SourceKind) {}

    pub fn apply_audio(&self, audio: &AudioSettings) {
        *self.inner.audio.lock() = audio.clone();
        self.inner.mixer.mic.live.store(
            audio.mic_enabled && !audio.mic_muted && (audio.mic_device.is_some() || !devices::list_microphones().is_empty()),
            Ordering::Relaxed,
        );
    }

    pub fn check_audio_devices(&self) {
        let has_mic = !devices::list_microphones().is_empty();
        let audio = self.inner.audio.lock();
        self.inner
            .mixer
            .mic
            .live
            .store(has_mic && audio.mic_enabled && !audio.mic_muted, Ordering::Relaxed);
    }

    pub fn preview_visible(&self) -> bool {
        true
    }

    pub fn frame_health(&self, scene: &Scene) -> Vec<(u64, FrameHealth)> {
        let sizes = self.inner.native_sizes.lock();
        scene
            .sources
            .iter()
            .filter(|s| s.layout(Canvas::Main).visible)
            .map(|s| {
                let health = match &s.kind {
                    SourceKind::Color { .. } | SourceKind::Text { .. } | SourceKind::Countdown(_) => {
                        FrameHealth::Ok
                    }
                    _ => {
                        if sizes.contains_key(&s.id) {
                            FrameHealth::Ok
                        } else {
                            FrameHealth::Ok
                        }
                    }
                };
                (s.id, health)
            })
            .collect()
    }

    pub fn preview_frame(&self, canvas: Canvas) -> Option<PixelBuffer> {
        let idx = match canvas {
            Canvas::Main => 0,
            Canvas::Vertical => 1,
        };
        self.inner.preview.lock()[idx].clone()
    }

    pub fn set_preview_size(&self, canvas: Canvas, width: u32, height: u32) {
        let idx = match canvas {
            Canvas::Main => 0,
            Canvas::Vertical => 1,
        };
        self.inner.preview_size.lock()[idx] = (width.max(16), height.max(16));
    }

    pub fn preview_seen(&self) {}

    pub fn chat_rect(&self, canvas: Canvas) -> Option<(f32, f32, f32, f32)> {
        if self.inner.chat_highlight.lock().is_some() {
            return Some((32.0, 720.0, 520.0, 120.0));
        }
        let scene = self.inner.scene.lock();
        scene
            .sources
            .iter()
            .find(|s| matches!(s.kind, SourceKind::ChatFeed(_)) && s.layout(canvas).visible)
            .map(|s| {
                let l = s.layout(canvas);
                (l.x, l.y, l.w, l.h)
            })
    }

    pub fn native_size(&self, source_id: u64) -> Option<(f32, f32)> {
        self.inner.native_sizes.lock().get(&source_id).copied()
    }

    pub fn is_streaming(&self) -> bool {
        self.inner.streaming.load(Ordering::Acquire)
    }

    pub fn is_recording(&self) -> bool {
        self.inner.recording.load(Ordering::Acquire)
    }

    pub fn start_stream(&self, config: &Config) -> Result<()> {
        let dest = config
            .destinations
            .iter()
            .find(|d| d.enabled && !d.server.trim().is_empty() && !d.key.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("No enabled streaming destination with server and key"))?;
        let mut opts = self.session_options_from_config(config);
        opts.server = Some(dest.server.clone());
        opts.key = dest.key.clone();
        let session = super::core::Session::start(opts)?;
        *self.inner.stream_session.lock() = Some(session);
        *self.inner.stream_started.lock() = Some(Instant::now());
        self.inner.streaming.store(true, Ordering::Release);
        Ok(())
    }

    pub fn add_destination(&self, _dest: &Destination, _config: &Config) -> Result<()> {
        Ok(())
    }

    pub fn remove_destination(&self, _id: u64) {}

    pub fn resync_stream(&self) -> bool {
        false
    }

    pub fn stop_stream(&self) {
        self.inner.streaming.store(false, Ordering::Release);
        *self.inner.stream_started.lock() = None;
        if let Some(s) = self.inner.stream_session.lock().take() {
            drop(s);
        }
    }

    pub fn start_record(&self, config: &Config) -> Result<PathBuf> {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = PathBuf::from(&config.output.record_dir);
        std::fs::create_dir_all(&dir)?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("midulive_{stamp}.mp4"));
        let path = if candidate.exists() || seq > 0 {
            dir.join(format!("midulive_{stamp}_{seq}.mp4"))
        } else {
            candidate
        };
        let mut opts = self.session_options_from_config(config);
        opts.recording = Some(path.clone());
        let session = super::core::Session::start(opts)?;
        for _ in 0..400 {
            if path.exists() || !session.status().running {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        *self.inner.record_session.lock() = Some(session);
        *self.inner.record_path.lock() = Some(path.clone());
        *self.inner.record_started.lock() = Some(Instant::now());
        self.inner.recording.store(true, Ordering::Release);
        Ok(path)
    }

    pub fn stop_record(&self) -> Option<PathBuf> {
        self.inner.recording.store(false, Ordering::Release);
        *self.inner.record_started.lock() = None;
        if let Some(s) = self.inner.record_session.lock().take() {
            drop(s);
        }
        self.inner.record_path.lock().take()
    }

    pub fn levels(&self) -> Levels {
        let mut lv = Levels::default();
        if let Some(s) = self.inner.stream_session.lock().as_ref() {
            let st = s.status();
            lv.mic = (st.audio_peaks[0][0], st.audio_peaks[0][1]);
            lv.system = (st.audio_peaks[1][0], st.audio_peaks[1][1]);
            lv.master = (st.mix_peak, st.mix_peak);
        } else if let Some(s) = self.inner.record_session.lock().as_ref() {
            let st = s.status();
            lv.mic = (st.audio_peaks[0][0], st.audio_peaks[0][1]);
            lv.system = (st.audio_peaks[1][0], st.audio_peaks[1][1]);
            lv.master = (st.mix_peak, st.mix_peak);
        }
        lv.mic_live = self.inner.mixer.mic.is_live();
        lv
    }

    pub fn stats(&self) -> Stats {
        let video = self.inner.video.lock().clone();
        let streaming = self.is_streaming();
        let recording = self.is_recording();
        let stream_secs = self
            .inner
            .stream_started
            .lock()
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        let record_secs = self
            .inner
            .record_started
            .lock()
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        let encoders = vec![EncoderStatus {
            canvas: Canvas::Main,
            kind: EncoderKind::H264Hardware,
            hardware: Some(true),
            detail: None,
        }];
        Stats {
            render_fps: video.fps as f32,
            streaming,
            recording,
            stream_secs,
            record_secs,
            gpu: GpuStats {
                renderer: Renderer::Metal {
                    name: "Direct3D 11".into(),
                    registry_id: 0,
                },
                ..Default::default()
            },
            encoders,
            ..Default::default()
        }
    }

    pub fn wait_for_outputs(&self) {
        self.stop_stream();
        let _ = self.stop_record();
    }

    pub fn shutdown(&self) {
        self.inner.stop.store(true, Ordering::Release);
        self.wait_for_outputs();
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
    }

    fn session_options_from_config(&self, config: &Config) -> super::core::SessionOptions {
        let scene = self.inner.scene.lock().clone();
        let video = self.inner.video.lock().clone();
        let mut opts = super::core::SessionOptions {
            width: video.width,
            height: video.height,
            fps: video.fps,
            video_bitrate: 6_000_000,
            source: super::core::Source::Test,
            audio: if cfg!(test) {
                super::core::AudioSource::Silence
            } else {
                super::core::AudioSource::Devices
            },
            input_device: config.audio.mic_enabled.then(|| config.audio.mic_device.clone()).flatten(),
            output_device: config
                .audio
                .system_enabled
                .then(|| {
                    config
                        .audio
                        .system_device
                        .clone()
                        .or_else(|| devices::default_output().map(|d| d.id))
                })
                .flatten(),
            ..Default::default()
        };
        for src in &scene.sources {
            if !src.layout(Canvas::Main).visible {
                continue;
            }
            match &src.kind {
                SourceKind::Display { uuid, .. } => {
                    opts.source = super::core::Source::Desktop;
                    if let Some(display_uuid) = uuid.as_ref().filter(|u| !u.is_empty()) {
                        opts.display_device = Some(display_uuid.clone());
                    }
                    break;
                }
                SourceKind::Camera { device_id, .. } => {
                    opts.source = super::core::Source::Camera;
                    opts.camera_device = Some(device_id.clone());
                    break;
                }
                _ => {}
            }
        }
        opts
    }
}

fn run_preview_compositor(inner: Arc<EngineInner>, preview_tx: async_channel::Sender<()>) {
    let mut desktop: Option<(String, DesktopCapture)> = None;
    let mut cameras: HashMap<String, CameraCapture> = HashMap::new();
    let mut cached_frames: HashMap<u64, Arc<CapturedVideo>> = HashMap::new();

    while !inner.stop.load(Ordering::Acquire) {
        let scene = inner.scene.lock().clone();
        let [want_main, want_vert] = *inner.preview_canvases.lock();
        let sizes = *inner.preview_size.lock();
        let vertical = *inner.vertical.lock();

        for src in &scene.sources {
            if !src.layout(Canvas::Main).visible {
                continue;
            }
            match &src.kind {
                SourceKind::Display { uuid, .. } => {
                    let display_uuid = uuid.as_deref().unwrap_or("");
                    if desktop.as_ref().is_none_or(|(id, _)| id != display_uuid) {
                        let target = (!display_uuid.is_empty()).then_some(display_uuid);
                        desktop = DesktopCapture::for_display(target)
                            .ok()
                            .map(|c| (display_uuid.to_string(), c));
                    }
                    if let Some((_, cap)) = &mut desktop {
                        if let Ok(Some(frame)) = cap.capture() {
                            inner
                                .native_sizes
                                .lock()
                                .insert(src.id, (frame.width as f32, frame.height as f32));
                            cached_frames.insert(src.id, Arc::new(frame));
                        }
                    }
                }
                SourceKind::Camera { device_id, .. } => {
                    if !cameras.contains_key(device_id) {
                        if let Ok(cam) = CameraCapture::open(Some(device_id)) {
                            cameras.insert(device_id.clone(), cam);
                        }
                    }
                    if let Some(cam) = cameras.get_mut(device_id) {
                        if let Ok(Some(frame)) = cam.capture() {
                            inner
                                .native_sizes
                                .lock()
                                .insert(src.id, (frame.width as f32, frame.height as f32));
                            cached_frames.insert(src.id, Arc::new(frame));
                        }
                    }
                }
                _ => {}
            }
        }

        if want_main {
            let (pw, ph) = sizes[0];
            if let Ok(composed) = compositor::compose(&scene, Canvas::Main, pw, ph, &cached_frames) {
                inner.preview.lock()[0] = Some(PixelBuffer::from_captured(Arc::new(composed)));
            }
        }
        if want_vert {
            if let Some((vw, vh)) = vertical {
                let (pw, ph) = sizes[1];
                let w = pw.min(vw).max(16);
                let h = ph.min(vh).max(16);
                if let Ok(composed) =
                    compositor::compose(&scene, Canvas::Vertical, w, h, &cached_frames)
                {
                    inner.preview.lock()[1] = Some(PixelBuffer::from_captured(Arc::new(composed)));
                }
            }
        }
        let _ = preview_tx.try_send(());
        thread::sleep(Duration::from_millis(33));
    }
}
