//! Basic Windows live controls; session settings are deliberately not persisted.
use crate::windows_engine::core::{AudioSource, Session, SessionOptions, Source};
use anyhow::{Result, bail};
use gpui_kit::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
};
use gpui_kit::{prelude::*, *};
use std::{cell::Cell, rc::Rc, time::Duration};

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

struct LivePanel {
    server: Entity<InputState>,
    key: Entity<InputState>,
    recording: Entity<InputState>,
    source: Source,
    audio: AudioSource,
    session: Option<Session>,
    message: String,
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
                            this.message = if let Some(error) = state.error {
                                format!("Stopped: {error}")
                            } else if state.running {
                                format!(
                                    "Running: {:.1}s | video {} | AAC {}",
                                    state.elapsed_ms as f64 / 1000.,
                                    state.video_frames,
                                    state.audio_packets
                                )
                            } else {
                                format!(
                                    "Finished: {} video frames, {} AAC packets",
                                    state.video_frames, state.audio_packets
                                )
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
        Self {
            server: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("rtmp://server/app (optional when recording)")
            }),
            key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Stream key")
                    .masked(true)
            }),
            recording: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("C:\\Videos\\new-recording.flv (optional when streaming)")
            }),
            source: Source::Desktop,
            audio: AudioSource::System,
            session: None,
            message: "Ready. Choose a destination, then start.".into(),
        }
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        let server = self.server.read(cx).value().trim().to_string();
        let recording = self.recording.read(cx).value().trim().to_string();
        let options = SessionOptions {
            source: self.source,
            audio: self.audio,
            server: (!server.is_empty()).then_some(server),
            key: self.key.read(cx).value().to_string(),
            recording: (!recording.is_empty()).then(|| recording.into()),
            ..Default::default()
        };
        match Session::start(options) {
            Ok(session) => {
                self.session = Some(session);
                self.message = "Starting native capture and encoders...".into();
            }
            Err(error) => self.message = error.to_string(),
        }
        cx.notify();
    }
}
impl Render for LivePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.session.as_ref().is_some_and(|s| s.status().running);
        div().size_full().flex().flex_col().gap_4().p_6().bg(rgb(0x151a22)).text_color(rgb(0xe4eaf2))
            .child(div().text_xl().child("Midulive — Windows live"))
            .child(div().child("1280×720 · 30 FPS · H.264 4 Mbps · AAC 128 kbps"))
            .child(div().child("Captures the primary monitor. Keep private content off that display."))
            .child(Button::new("source").label(format!("Source: {:?}",self.source)).disabled(running)
                .on_click(cx.listener(|this,_,_,cx|{this.source=if this.source==Source::Desktop{Source::Test}else{Source::Desktop};cx.notify();})))
            .child(Button::new("audio").label(format!("Audio: {:?}",self.audio)).disabled(running)
                .on_click(cx.listener(|this,_,_,cx|{this.audio=match this.audio{AudioSource::System=>AudioSource::Microphone,AudioSource::Microphone=>AudioSource::Silence,AudioSource::Silence=>AudioSource::System};cx.notify();})))
            .child(div().child("RTMP server"))
            .child(Input::new(&self.server).disabled(running))
            .child(Input::new(&self.key).disabled(running))
            .child(div().child("Optional local FLV recording (new file only)"))
            .child(Input::new(&self.recording).disabled(running))
            .child(Button::new("start-live").primary().label("Start").disabled(running)
                .on_click(cx.listener(|this,_,_,cx|this.start(cx))))
            .child(Button::new("stop-live").label("Stop and finish recording").disabled(!running)
                .on_click(cx.listener(|this,_,_,cx|{if let Some(session)=&this.session{session.request_stop();}this.message="Stopping and flushing media...".into();cx.notify();})))
            .child(div().child(self.message.clone()))
            .child(div().text_sm().child("Initial CPU/software encoder path. Scene editing, camera, browser sources and automatic reconnect are not available here yet. Closing waits for the media session to flush."))
    }
}

pub fn run_panel() -> Result<()> {
    let failed = Rc::new(Cell::new(false));
    let result = failed.clone();
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(880.), px(780.)), cx);
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(700.), px(720.))),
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
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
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
