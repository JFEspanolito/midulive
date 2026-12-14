//! Basic Windows live controls with local device and recording-path preferences.
#[path = "settings.rs"]
mod settings;
use settings::LiveSettings;
use crate::windows_engine::audio::AudioControls;
use crate::i18n::{self, Language, tr};
use crate::windows_engine::core::{AudioSource, Session, SessionOptions, Source};
use anyhow::{Result, bail};
use gpui_kit::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    slider::{Slider, SliderEvent, SliderState},
};
use gpui_kit::{prelude::*, *};
use std::{cell::Cell, rc::Rc, time::Duration};

const BITRATE_MBPS: [u32; 9] = [2, 4, 6, 8, 12, 16, 24, 32, 50];

// Matches Platform::ALL and Platform::default_server in common/config.rs.
const POPULAR_STREAMS: [(&str, &str); 8] = [
    ("YouTube", "rtmps://a.rtmps.youtube.com:443/live2"),
    ("Twitch", "rtmps://live.twitch.tv:443/app"),
    ("Kick", "rtmps://fa723fc1b171.global-contribute.live-video.net:443/app"),
    ("Instagram", "rtmps://live-upload.instagram.com:443/rtmp"),
    ("TikTok", ""),
    ("X", "rtmps://va.pscp.tv:443/x"),
    ("Facebook", "rtmps://live-api-s.facebook.com:443/rtmp"),
    ("Custom", ""),
];

fn stream_key_page(server: &str) -> Option<&'static str> {
    let server = server.trim().trim_end_matches('/');
    let (name, _) = POPULAR_STREAMS.iter().find(|(_, url)| !url.is_empty() && *url == server)?;
    match *name {
        "YouTube" => Some("https://studio.youtube.com/"),
        "Twitch" => Some("https://dashboard.twitch.tv/settings/stream"),
        "Kick" => Some("https://dashboard.kick.com/channel/stream"),
        "Instagram" => Some("https://www.instagram.com/"),
        "X" => Some("https://x.com/i/live-studio"),
        "Facebook" => Some("https://www.facebook.com/live/producer"),
        _ => None,
    }
}

fn monitor_quality(width: u32, height: u32, refresh_num: u32, refresh_den: u32) -> (u32, u32, u32, u32) {
    let scale = (3840.0 / width.max(1) as f64).min(2160.0 / height.max(1) as f64).min(1.0);
    let width = ((width as f64 * scale) as u32) & !1;
    let height = ((height as f64 * scale) as u32) & !1;
    let hz = if refresh_den == 0 || refresh_num <= refresh_den {
        30.0
    } else { refresh_num as f64 / refresh_den as f64 };
    let fps = if hz >= 59.0 { 60 } else if hz >= 29.0 { 30 } else { 15 };
    // Heuristic: 0.1 encoded bits per pixel per frame, rounded up to a menu preset.
    let mbps = (width as u64 * height as u64 * fps as u64).div_ceil(10_000_000);
    let bitrate = BITRATE_MBPS.into_iter().find(|&value| value as u64 >= mbps).unwrap_or(50) * 1_000_000;
    (width, height, fps, bitrate)
}

pub fn parse(arguments: &[String], key: String) -> Result<SessionOptions> {
    let mut options = SessionOptions {
        key,
        seconds: Some(10),
        ..Default::default()
    };
    let mut seen = std::collections::HashSet::new();
    let mut iter = arguments.iter();
    while let Some(flag) = iter.next() {
        if !seen.insert(flag.as_str()) {
            bail!("Duplicate live option: {flag}");
        }
        let value = iter
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing value for live option"))?;
        match flag.as_str() {
            "--record" => options.recording = Some(value.into()),
            "--rtmp" => options.server = Some(value.clone()),
            "--seconds" => {
                options.seconds = Some(
                    value
                        .parse()
                        .map_err(|_| anyhow::anyhow!("Invalid duration"))?,
                )
            }
            "--fps" => options.fps = value.parse().map_err(|_| anyhow::anyhow!("Invalid FPS"))?,
            "--size" => {
                let (w, h) = value
                    .split_once('x')
                    .ok_or_else(|| anyhow::anyhow!("Use WIDTHxHEIGHT"))?;
                options.width = w.parse().map_err(|_| anyhow::anyhow!("Invalid width"))?;
                options.height = h.parse().map_err(|_| anyhow::anyhow!("Invalid height"))?;
            }
            "--source" => {
                options.source = match value.as_str() {
                    "desktop" => Source::Desktop,
                    "test" => Source::Test,
                    _ => bail!("Source must be desktop or test"),
                }
            }
            "--audio" => {
                options.audio = match value.as_str() {
                    "system" => AudioSource::System,
                    "mic" => AudioSource::Microphone,
                    "silence" => AudioSource::Silence,
                    _ => bail!("Audio must be system, mic or silence"),
                }
            }
            _ => bail!("Unknown live option"), // Do not echo arbitrary argv that could contain a secret.
        }
    }
    options.validate()?;
    Ok(options)
}

pub fn run_cli(arguments: &[String]) -> Result<()> {
    let options = parse(
        arguments,
        std::env::var("MIDULIVE_STREAM_KEY").unwrap_or_default(),
    )?;
    let mut session = Session::start(options)?;
    session.join();
    let status = session.status();
    if let Some(error) = status.error {
        bail!("{error}");
    }
    println!("{}", serde_json::to_string(&status)?);
    Ok(())
}

enum PanelMessage {
    Ready,
    DisplayError(String),
    AudioError(String),
    SettingsError(String),
    SaveError(String),
    AutoSetup(u32, u32, u32, u32),
    AutoError(String),
    Starting,
    Stopping,
    Stopped(String),
    Running(u64, u64, u64),
    Finished(u64, u64),
}

impl PanelMessage {
    fn text(&self) -> String {
        match self {
            Self::Ready => tr("Listo. Elige un destino y después inicia.", "Ready. Choose a destination, then start.").into(),
            Self::DisplayError(error) => trf!("No se pudieron detectar las pantallas: {error}", "Display discovery failed: {error}"),
            Self::AudioError(error) => trf!("No se pudieron detectar los dispositivos de audio: {error}", "Audio device discovery failed: {error}"),
            Self::SettingsError(error) => trf!("Configuración no disponible: {error}", "Settings unavailable: {error}"),
            Self::SaveError(error) => trf!("No se pudo guardar la configuración: {error}", "Could not save settings: {error}"),
            Self::AutoSetup(width, height, fps, mbps) => trf!("Configuración automática: {width}×{height}, {fps} FPS, {mbps} Mbps. Valores estimados; ajústalos si la salida no mantiene el ritmo.", "Auto setup: {width}×{height}, {fps} FPS, {mbps} Mbps. Estimated settings; adjust if output cannot keep up."),
            Self::AutoError(error) => trf!("Falló la configuración automática: {error}", "Auto setup failed: {error}"),
            Self::Starting => tr("Iniciando la captura nativa y los codificadores...", "Starting native capture and encoders...").into(),
            Self::Stopping => tr("Deteniendo y finalizando los archivos multimedia...", "Stopping and flushing media...").into(),
            Self::Stopped(error) => trf!("Detenido: {error}", "Stopped: {error}"),
            Self::Running(elapsed_ms, video_frames, audio_packets) => trf!("En curso: {:.1}s | vídeo {} | AAC {}", "Running: {:.1}s | video {} | AAC {}", *elapsed_ms as f64 / 1000., video_frames, audio_packets),
            Self::Finished(video_frames, audio_packets) => trf!("Finalizado: {} fotogramas de vídeo, {} paquetes AAC", "Finished: {} video frames, {} AAC packets", video_frames, audio_packets),
        }
    }
}

struct LivePanel {
    server: Entity<InputState>,
    key: Entity<InputState>,
    recording: Entity<InputState>,
    source: Source,
    quality: SessionOptions,
    audio_devices: Vec<platform_windows::AudioDeviceInfo>,
    displays: Vec<platform_windows::DisplayInfo>,
    session: Option<Session>,
    message: PanelMessage,
    language: Language,
    settings_path: Option<std::path::PathBuf>,
    audio_sliders: [Entity<SliderState>; 2],
    audio_peaks: [[f32; 2]; 2],
    mix_peak: f32,
}
impl LivePanel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if let Some(session) = &mut this.session {
                            let state = session.status();
                            (this.audio_peaks, this.mix_peak) = session.take_audio_peaks();
                            this.message = if let Some(error) = state.error {
                                PanelMessage::Stopped(error)
                            } else if state.running {
                                PanelMessage::Running(state.elapsed_ms, state.video_frames, state.audio_packets)
                            } else {
                                PanelMessage::Finished(state.video_frames, state.audio_packets)
                            };
                            if !state.running {
                                session.join();
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (displays, mut message) = match platform_windows::desktop_displays() {
            Ok(displays) => (displays, PanelMessage::Ready),
            Err(error) => (Vec::new(), PanelMessage::DisplayError(error.to_string())),
        };
        let audio_devices = platform_windows::audio_devices().unwrap_or_else(|error| {
            message = PanelMessage::AudioError(error.to_string());
            Vec::new()
        });
        let mut quality = SessionOptions::default();
        quality.audio = AudioSource::Devices;
        quality.output_device = audio_devices.iter().find(|device| !device.input && device.is_default).map(|device| device.id.clone());
        let defaults = LiveSettings {
            input_device: quality.input_device.clone(),
            output_device: quality.output_device.clone(),
            display_device: displays.iter().find(|display| display.primary).map(|display| display.device_name.clone()),
            recording_path: String::new(),
            language: Language::System,
            audio_controls: quality.audio_controls,
        };
        let (settings_path, saved, settings_error) = match settings::path().and_then(|path| {
            LiveSettings::load_or_create(&path, &defaults).map(|saved| (path, saved))
        }) {
            Ok((path, saved)) => (Some(path), saved, None),
            Err(error) => (None, defaults, Some(PanelMessage::SettingsError(format!("{error:#}")))),
        };
        i18n::apply(saved.language);
        quality.input_device = saved.input_device;
        quality.output_device = saved.output_device;
        quality.display_device = saved.display_device;
        quality.audio_controls = saved.audio_controls;
        let server = cx.new(|cx| InputState::new(window, cx).placeholder(tr("rtmp://servidor/app (opcional al grabar)", "rtmp://server/app (optional when recording)")));
        cx.subscribe_in(&server, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) { cx.notify(); }
        }).detach();
        let recording = cx.new(|cx| InputState::new(window, cx)
            .default_value(saved.recording_path)
            .placeholder(tr("C:\\Videos\\new-recording.flv (opcional al transmitir)", "C:\\Videos\\new-recording.flv (optional when streaming)")));
        cx.subscribe_in(&recording, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) { this.save_settings(cx); }
        }).detach();
        let audio_sliders = std::array::from_fn(|source| {
            let slider = cx.new(|_| SliderState::new().min(0.).max(2.).step(0.01).default_value(quality.audio_controls.sources[source].gain));
            cx.subscribe(&slider, move |this: &mut Self, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let mut controls = this.quality.audio_controls;
                controls.sources[source].gain = value.start();
                this.update_audio_controls(controls, matches!(event, SliderEvent::Release(_)), cx);
            }).detach();
            slider
        });
        let mut panel = Self {
            server,
            key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr("Clave de transmisión", "Stream key"))
                    .masked(true)
            }),
            recording,
            source: Source::Desktop,
            quality,
            audio_devices,
            displays,
            session: None,
            message,
            settings_path,
            audio_sliders,
            audio_peaks: [[0.0; 2]; 2],
            mix_peak: 0.0,
            language: saved.language,
        };
        panel.auto_setup(cx);
        if let Some(error) = settings_error { panel.message = error; }
        panel
    }
    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(path) = &self.settings_path else { return; };
        let settings = LiveSettings {
            input_device: self.quality.input_device.clone(),
            output_device: self.quality.output_device.clone(),
            display_device: self.quality.display_device.clone(),
            recording_path: self.recording.read(cx).value().to_string(),
            language: self.language,
            audio_controls: self.quality.audio_controls,
        };
        if let Err(error) = settings.save(path) {
            self.message = PanelMessage::SaveError(format!("{error:#}"));
        }
        cx.notify();
    }
    fn update_audio_controls(&mut self, controls: AudioControls, persist: bool, cx: &mut Context<Self>) {
        let result = controls.validate().and_then(|_| {
            self.session.as_ref().map_or(Ok(()), |session| session.set_audio_controls(controls))
        });
        if let Err(error) = result {
            self.message = PanelMessage::AudioError(error.to_string());
        } else {
            self.quality.audio_controls = controls;
            if persist { self.save_settings(cx); }
        }
        cx.notify();
    }
    fn set_language(&mut self, language: Language, window: &mut Window, cx: &mut Context<Self>) {
        self.language = language;
        i18n::apply(language);
        // Update placeholders on the existing entities, preserving typed values and masking.
        self.server.update(cx, |state, cx| {
            state.set_placeholder(tr("rtmp://servidor/app (opcional al grabar)", "rtmp://server/app (optional when recording)"), window, cx);
        });
        self.key.update(cx, |state, cx| {
            state.set_placeholder(tr("Clave de transmisión", "Stream key"), window, cx);
        });
        self.recording.update(cx, |state, cx| {
            state.set_placeholder(tr("C:\\Videos\\new-recording.flv (opcional al transmitir)", "C:\\Videos\\new-recording.flv (optional when streaming)"), window, cx);
        });
        self.save_settings(cx);
        cx.notify();
    }
    fn auto_setup(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> Result<()> {
            let displays = platform_windows::desktop_displays()?;
            let display = displays.iter().find(|display| {
                self.quality.display_device.as_ref().map_or(display.primary, |name| *name == display.device_name)
            }).ok_or_else(|| anyhow::anyhow!("Selected monitor is unavailable"))?;
            let (width, height, fps, bitrate) = monitor_quality(display.width, display.height, display.refresh_hz, 1);
            anyhow::ensure!(width >= 320 && height >= 180, "Monitor resolution is below the supported minimum");
            self.quality.width = width;
            self.quality.height = height;
            self.quality.fps = fps;
            self.quality.video_bitrate = bitrate;
            self.message = PanelMessage::AutoSetup(width, height, fps, bitrate / 1_000_000);
            self.displays = displays;
            Ok(())
        })();
        if let Err(error) = result { self.message = PanelMessage::AutoError(error.to_string()); }
        cx.notify();
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        let server = self.server.read(cx).value().trim().to_string();
        let recording = self.recording.read(cx).value().trim().to_string();
        let options = SessionOptions {
            source: self.source,
            server: (!server.is_empty()).then_some(server),
            key: self.key.read(cx).value().to_string(),
            recording: (!recording.is_empty()).then(|| recording.into()),
            ..self.quality.clone()
        };
        match Session::start(options) {
            Ok(session) => {
                self.session = Some(session);
                self.message = PanelMessage::Starting;
            }
            Err(error) => self.message = PanelMessage::Stopped(error.to_string()),
        }
        cx.notify();
    }
}
impl Render for LivePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.session.as_ref().is_some_and(|s| s.status().running);
        let selected_language = self.language;
        let weak = cx.entity().downgrade();
        let language = Button::new("language").label(selected_language.label())
            .text_color(rgb(0x000000)).dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for language in Language::ALL {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(language.label())
                        .checked(language == selected_language).on_click(move |_, window, cx| {
                            weak.update(cx, |this, cx| this.set_language(language, window, cx)).ok();
                        }));
                }
                menu
            });
        let key_page = stream_key_page(self.server.read(cx).value().as_ref());
        let get_stream_key = Button::new("get-stream-key").label(tr("Obtener mi clave", "Get my Stream Key"))
            .w(px(190.)).flex_none().text_color(rgb(0x000000)).disabled(key_page.is_none())
            .on_click(move |_, _, cx| {
                if let Some(page) = key_page { cx.open_url(page); }
            });
        let server = self.server.clone();
        let popular_streams = Button::new("popular-streams").label(tr("Plataformas populares", "Popular streams"))
            .text_color(rgb(0x000000)).dropdown_caret(true).disabled(running).w(px(190.)).flex_none()
            .dropdown_menu(move |mut menu, _, _| {
                for (name, url) in POPULAR_STREAMS {
                    let server = server.clone();
                    menu = menu.item(PopupMenuItem::new(if name == "Custom" { tr("Personalizado", "Custom") } else { name }).on_click(move |_, window, cx| {
                        server.update(cx, |state, cx| {
                            state.set_value(url, window, cx);
                            state.set_placeholder(if url.is_empty() { tr("Pega la URL del servidor de tu plataforma de transmisión", "Paste the server URL from your streaming platform") } else { tr("Servidor RTMP", "RTMP server") }, window, cx);
                        });
                    }));
                }
                menu
            });
        let audio_select = |input: bool| {
            let selected = if input { self.quality.input_device.clone() } else { self.quality.output_device.clone() };
            let devices: Vec<_> = self.audio_devices.iter().filter(|device| device.input == input).cloned().collect();
            let label = devices.iter().find(|device| Some(&device.id) == selected.as_ref()).map(|device| device.name.clone())
                .unwrap_or_else(|| if selected.is_some() { tr("Dispositivo no disponible", "Unavailable device").into() } else { tr("Desactivado", "Off").into() });
            let weak = cx.entity().downgrade();
            Button::new(if input { "audio-input" } else { "audio-output" }).w_full()
                .label(label).text_color(rgb(0x000000)).dropdown_caret(true).disabled(running)
                .dropdown_menu(move |mut menu, _, _| {
                    let off_weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(tr("Desactivado", "Off")).checked(selected.is_none()).on_click(move |_, _, cx| {
                        off_weak.update(cx, |this, cx| {
                            if input { this.quality.input_device = None; } else { this.quality.output_device = None; }
                            this.save_settings(cx);
                            cx.notify();
                        }).ok();
                    }));
                    for device in &devices {
                        let weak = weak.clone();
                        let id = device.id.clone();
                        menu = menu.item(PopupMenuItem::new(format!("{}{}", device.name, if device.is_default { tr(" (Predeterminado)", " (Default)") } else { "" }))
                            .checked(selected.as_ref() == Some(&id)).on_click(move |_, _, cx| {
                                weak.update(cx, |this, cx| {
                                    if input { this.quality.input_device = Some(id.clone()); } else { this.quality.output_device = Some(id.clone()); }
                                    this.save_settings(cx);
                                    cx.notify();
                                }).ok();
                            }));
                    }
                    menu
                })
        };
        let audio_input = audio_select(true);
        let audio_output = audio_select(false);
        let audio_controls = (0..2).map(|source| {
            let control = self.quality.audio_controls.sources[source];
            let enabled = if source == 0 { self.quality.input_device.is_some() } else { self.quality.output_device.is_some() };
            let peaks = if running && enabled && !control.muted { self.audio_peaks[source] } else { [0.0; 2] };
            let peak = peaks[0].max(peaks[1]);
            let meter = div().flex().gap_1().children(peaks.into_iter().map(|peak| {
                div().flex_1().h(px(7.)).bg(rgb(0x303846))
                    .child(div().h_full().w(relative(peak.clamp(0.0, 1.0))).bg(rgb(if peak >= 1.0 { 0xe25353 } else { 0x47c98a })))
            }));
            div().flex_1().flex().flex_col().gap_1()
                .child(div().flex().gap_2().items_center()
                    .child(if source == 0 { tr("Entrada", "Input") } else { tr("Salida", "Output") })
                    .child(format!("{:.0}%", control.gain * 100.0))
                    .child(if peak >= 1.0 { tr("Saturación", "Clipping") } else if peak == 0.0 { tr("Sin señal", "No signal") } else { "" })
                    .child(Button::new(("audio-mute", source)).label(if control.muted { tr("Activar sonido", "Unmute") } else { tr("Silenciar", "Mute") })
                        .text_color(rgb(0x000000)).disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut controls = this.quality.audio_controls;
                            controls.sources[source].muted = !controls.sources[source].muted;
                            this.update_audio_controls(controls, true, cx);
                        }))))
                .child(Slider::new(&self.audio_sliders[source]).disabled(!enabled))
                .child(meter)
        }).collect::<Vec<_>>();
        let selected = self.quality.display_device.clone();
        let display_label = self.displays.iter().find(|display| selected.as_ref().map_or(display.primary, |name| *name == display.device_name))
            .map(|display| format!("{} · {}×{}", display.device_name, display.width, display.height))
            .unwrap_or_else(|| tr("Escritorio (no disponible)", "Desktop (unavailable)").into());
        let displays = self.displays.clone();
        let source_kind = self.source;
        let weak = cx.entity().downgrade();
        let source = Button::new("source").text_color(rgb(0x000000))
            .label(if source_kind == Source::Test { tr("Fuente: Patrón de prueba", "Source: Test pattern").into() } else { trf!("Fuente: {display_label}", "Source: {display_label}") })
            .dropdown_caret(true).disabled(running)
            .dropdown_menu(move |mut menu, _, _| {
                for display in &displays {
                    let weak = weak.clone();
                    let name = display.device_name.clone();
                    let checked = source_kind == Source::Desktop && selected.as_ref().map_or(display.primary, |selected| *selected == name);
                    menu = menu.item(PopupMenuItem::new(format!("{} · {}×{}{}{}", name, display.width, display.height, if display.primary { tr(" (Principal)", " (Primary)") } else { "" }, if display.rotated { tr(" (Rotada)", " (Rotated)") } else { "" }))
                        .checked(checked).on_click(move |_, _, cx| {
                            weak.update(cx, |this, cx| { this.source = Source::Desktop; this.quality.display_device = Some(name.clone()); this.save_settings(cx); cx.notify(); }).ok();
                        }));
                }
                let weak = weak.clone();
                menu.item(PopupMenuItem::new(tr("Patrón de prueba", "Test pattern")).checked(source_kind == Source::Test).on_click(move |_, _, cx| {
                    weak.update(cx, |this, cx| { this.source = Source::Test; cx.notify(); }).ok();
                }))
            });
        let weak = cx.entity().downgrade();
        let resolution = Button::new("video-resolution").w_full().text_color(rgb(0x000000))
            .label(format!("{}×{}", self.quality.width, self.quality.height)).dropdown_caret(true).disabled(running)
            .dropdown_menu(move |mut menu, _, _| {
                for (width, height) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(format!("{width}×{height}")).on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| {
                            this.quality.width = width;
                            this.quality.height = height;
                            cx.notify();
                        }).ok();
                    }));
                }
                menu
            });
        let weak = cx.entity().downgrade();
        let fps = Button::new("video-fps").w_full().text_color(rgb(0x000000))
            .label(self.quality.fps.to_string()).dropdown_caret(true).disabled(running)
            .dropdown_menu(move |mut menu, _, _| {
                for fps in [15, 30, 60] {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(fps.to_string()).on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| { this.quality.fps = fps; cx.notify(); }).ok();
                    }));
                }
                menu
            });
        let weak = cx.entity().downgrade();
        let bitrate = Button::new("video-bitrate").w_full().text_color(rgb(0x000000))
            .label(format!("{} Mbps", self.quality.video_bitrate / 1_000_000)).dropdown_caret(true).disabled(running)
            .dropdown_menu(move |mut menu, _, _| {
                for mbps in BITRATE_MBPS {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(format!("{mbps} Mbps")).on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| { this.quality.video_bitrate = mbps * 1_000_000; cx.notify(); }).ok();
                    }));
                }
                menu
            });
        div().size_full().flex().flex_col().gap_4().p_6().bg(rgb(0x151a22)).text_color(rgb(0xe4eaf2))
            .child(div().text_xl().child(tr("Midulive — Transmisión en Windows", "Midulive — Windows live")))
            .child(div().flex().gap_2().items_center().child(tr("Idioma", "Language")).child(language))
            .child(div().child(format!("{}×{} · {} FPS · H.264 {} Mbps · AAC 128 kbps", self.quality.width, self.quality.height, self.quality.fps, self.quality.video_bitrate / 1_000_000)))
            .child(div().child(tr("Captura el monitor seleccionado. Mantén el contenido privado fuera de esa pantalla.", "Captures the selected monitor. Keep private content off that display.")))
            .child(source)
            .child(div().grid().grid_cols(4).gap_2().items_center()
                .child(tr("Entrada", "Input")).child(audio_input)
                .child(tr("Salida", "Output")).child(audio_output))
            .child(div().flex().gap_4().children(audio_controls))
            .when(running && self.mix_peak >= 1.0, |el| el.child(div().text_color(rgb(0xe25353)).child(tr("La mezcla satura: reduce la ganancia", "Mix clipping: lower gain"))))
            .child(div().child(tr("Servidor RTMP", "RTMP server")))
            .child(div().flex().gap_2().items_center()
                .child(div().flex_1().min_w_0().child(Input::new(&self.server).text_color(rgb(0x000000)).disabled(running)))
                .child(popular_streams))
            .child(div().flex().gap_2().items_center()
                .child(div().flex_1().min_w_0().child(Input::new(&self.key).text_color(rgb(0x000000)).disabled(running)))
                .child(get_stream_key))
            .child(div().child(tr("Grabación local FLV opcional (solo archivos nuevos)", "Optional local FLV recording (new file only)")))
            .child(Input::new(&self.recording).text_color(rgb(0x000000)).disabled(running))
            .child(div().grid().grid_cols(7).gap_2().items_center()
                .child(tr("Resolución", "Resolution")).child(resolution)
                .child("FPS").child(fps)
                .child(tr("Tasa de bits", "Bitrate")).child(bitrate)
                .child(Button::new("auto-setup").label(tr("Autoajuste", "Auto setup")).text_color(rgb(0x000000)).disabled(running)
                    .on_click(cx.listener(|this, _, _, cx| this.auto_setup(cx)))))
            .child(Button::new("start-live").primary().label(tr("Iniciar", "Start")).disabled(running)
                .on_click(cx.listener(|this,_,_,cx|this.start(cx))))
            .child(Button::new("stop-live").label(tr("Detener y finalizar la grabación", "Stop and finish recording")).text_color(rgb(0x000000)).disabled(!running)
                .on_click(cx.listener(|this,_,_,cx|{if let Some(session)=&this.session{session.request_stop();}this.message=PanelMessage::Stopping;cx.notify();})))
            .child(div().child(self.message.text()))
            .child(div().text_sm().child(tr("Codificación inicial por CPU/software. La edición de escenas, cámara, fuentes de navegador y reconexión automática aún no están disponibles aquí. Al cerrar se espera a que finalice la sesión multimedia.", "Initial CPU/software encoder path. Scene editing, camera, browser sources and automatic reconnect are not available here yet. Closing waits for the media session to flush.")))
    }
}

pub fn run_panel() -> Result<()> {
    let failed = Rc::new(Cell::new(false));
    let result = failed.clone();
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1040.), px(780.)), cx);
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.), px(720.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Midulive - Windows live".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| LivePanel::new(window, cx)),
            );
            if let Err(error) = opened {
                failed.set(true);
                log::error!("Cannot open Windows live controls: {error:#}");
                cx.quit();
            }
            cx.activate(true);
        });
    anyhow::ensure!(!result.get(), "Windows live controls could not open");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AudioSource, Source, parse};
    #[test]
    fn stream_key_button_requires_a_known_nonempty_server() {
        for (_, server) in super::POPULAR_STREAMS {
            assert_eq!(super::stream_key_page(server).is_some(), !server.is_empty());
        }
        assert_eq!(super::stream_key_page(" rtmps://live.twitch.tv:443/app/ "), Some("https://dashboard.twitch.tv/settings/stream"));
        assert!(super::stream_key_page("").is_none());
        assert!(super::stream_key_page("rtmps://custom.example/app").is_none());
        assert!(super::stream_key_page("rtmps://live.twitch.tv:443/app/other").is_none());
    }
    #[test]
    fn auto_setup_uses_monitor_mode_and_supported_quality_limits() {
        assert_eq!(super::monitor_quality(2560, 1440, 60000, 1001), (2560, 1440, 60, 24_000_000));
        assert_eq!(super::monitor_quality(1920, 1080, 144, 1), (1920, 1080, 60, 16_000_000));
        assert_eq!(super::monitor_quality(2560, 1440, 30, 1), (2560, 1440, 30, 12_000_000));
        assert_eq!(super::monitor_quality(7680, 2160, 60, 1), (3840, 1080, 60, 32_000_000));
        assert_eq!(super::monitor_quality(3840, 2160, 0, 0), (3840, 2160, 30, 32_000_000));
    }
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn legacy_cli_audio_modes_keep_neutral_controls_and_status_output() {
        for mode in ["system", "mic", "silence"] {
            let options = parse(&args(&["--rtmp", "rtmp://localhost/live", "--audio", mode]), "secret".into()).unwrap();
            assert_eq!(options.audio_controls, super::AudioControls::default());
        }
        let json = serde_json::to_value(crate::windows_engine::core::SessionStatus::default()).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 5);
        assert!(json.get("audio_peaks").is_none());
        assert!(json.get("mix_peak").is_none());
    }

    #[test]
    fn live_options_validate_without_starting_native_devices() {
        let good = args(&[
            "--rtmp",
            "rtmp://127.0.0.1/live",
            "--source",
            "test",
            "--audio",
            "silence",
            "--seconds",
            "2",
        ]);
        let options = parse(&good, "secret".into()).unwrap();
        assert_eq!(options.source, Source::Test);
        assert_eq!(options.audio, AudioSource::Silence);
        assert_eq!(options.seconds, Some(2));
        assert!(parse(&good, String::new()).is_err());
        for invalid in [
            vec!["--seconds", "0"],
            vec!["--fps", "29"],
            vec!["--audio", "other"],
            vec!["--size", "321x720"],
            vec!["--rtmp"],
            vec!["--unknown", "secret"],
            vec!["--seconds", "2", "--seconds", "3"],
        ] {
            assert!(parse(&args(&invalid), "secret".into()).is_err());
        }
    }
}
