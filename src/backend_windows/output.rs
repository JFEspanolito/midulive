#![allow(dead_code)]
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum OutputMode {
    Stream,
    Record,
    Both,
}

impl OutputMode {
    pub(super) fn badge(self, seconds: u64) -> String {
        let kind = match self {
            Self::Stream => tr("EN VIVO", "LIVE"),
            Self::Record => "REC",
            Self::Both => tr("EN VIVO + REC", "LIVE + REC"),
        };
        format!(
            "{kind}  {:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }

    fn ready(self, server: &str, path: &str) -> bool {
        (self == Self::Record || !server.trim().is_empty())
            && (self == Self::Stream || !path.trim().is_empty())
    }
}

struct Active<T> {
    session: T,
    mode: OutputMode,
    stopping: bool,
}

// GPUI serializes these transitions on the UI thread. Keep ownership until join,
// even when the worker has already published its final status.
pub(super) struct Outputs<T> {
    active: Option<Active<T>>,
    picker_revision: u64,
}

impl<T> Default for Outputs<T> {
    fn default() -> Self {
        Self {
            active: None,
            picker_revision: 0,
        }
    }
}

impl<T> Outputs<T> {
    pub(super) fn session(&self) -> Option<&T> {
        self.active.as_ref().map(|active| &active.session)
    }

    pub(super) fn mode(&self) -> Option<OutputMode> {
        self.active.as_ref().map(|active| active.mode)
    }

    pub(super) fn stopping(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.stopping)
    }

    fn start(&mut self, mode: OutputMode, launch: impl FnOnce() -> Result<T>) -> Result<bool> {
        if self.active.is_some() {
            return Ok(false);
        }
        self.invalidate_picker();
        self.active = Some(Active {
            session: launch()?,
            mode,
            stopping: false,
        });
        Ok(true)
    }

    fn request_stop(&mut self) -> Option<&T> {
        let active = self.active.as_mut().filter(|active| !active.stopping)?;
        active.stopping = true;
        Some(&active.session)
    }

    pub(super) fn finish(&mut self, join: impl FnOnce(&mut T)) {
        if let Some(active) = &mut self.active {
            join(&mut active.session);
            self.active = None;
        }
    }

    pub(super) fn invalidate_picker(&mut self) {
        self.picker_revision = self.picker_revision.wrapping_add(1);
    }

    fn open_picker(&mut self) -> Option<u64> {
        if self.active.is_some() {
            return None;
        }
        self.invalidate_picker();
        Some(self.picker_revision)
    }

    fn accept_path(&mut self, revision: u64) -> bool {
        if self.active.is_some() || revision != self.picker_revision {
            return false;
        }
        self.invalidate_picker();
        true
    }
}

impl LivePanel {
    pub(super) fn stop_output(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.outputs.request_stop() {
            session.request_stop();
            self.message = PanelMessage::Stopping;
            cx.notify();
        }
    }

    pub(super) fn output_panels(&self, running: bool, cx: &mut Context<Self>) -> (Div, Div) {
        let key_page = stream_key_page(self.server.read(cx).value().as_ref());
        let get_stream_key = Button::new("get-stream-key")
            .label(tr("Obtener mi clave", "Get my Stream Key"))
            .w(relative(0.4))
            .min_w(px(172.))
            .flex_none()
            .disabled(key_page.is_none() || running)
            .on_click(move |_, _, cx| {
                if let Some(page) = key_page {
                    cx.open_url(page);
                }
            });

        let server = self.server.clone();
        let popular_streams = Button::new("popular-streams")
            .label(tr("Plataformas populares", "Popular streams"))
            .dropdown_caret(true)
            .disabled(running)
            .w(relative(0.4)).min_w(px(172.))
            .flex_none()
            .dropdown_menu(move |mut menu, _, _| {
                for platform in Platform::ALL {
                    let url = platform.default_server();
                    let server = server.clone();
                    menu = menu.item(PopupMenuItem::new(platform.label()).on_click(move |_, window, cx| {
                        server.update(cx, |state, cx| {
                            state.set_value(url, window, cx);
                            state.set_placeholder(
                                if url.is_empty() {
                                    tr("Pega la URL del servidor de tu plataforma de transmisión", "Paste the server URL from your streaming platform")
                                } else {
                                    tr("Servidor RTMP", "RTMP server")
                                },
                                window,
                                cx,
                            );
                        });
                    }));
                }
                menu
            });

        let choose_recording = Button::new("choose-recording-path")
            .label(tr("Elegir archivo", "Choose file"))
            .flex_none()
            .disabled(running)
            .on_click(cx.listener(|this, _, window, cx| {
                let Some(ticket) = this.outputs.open_picker() else {
                    return;
                };
                let directory = dirs::video_dir()
                    .or_else(dirs::home_dir)
                    .unwrap_or_default();
                let path = cx.prompt_for_new_path(&directory, Some("recording.flv"));
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(path))) = path.await else {
                        return;
                    };
                    this.update_in(cx, |this, window, cx| {
                        if !this.outputs.accept_path(ticket) {
                            return;
                        }
                        this.recording.update(cx, |input, cx| {
                            input.set_value(path.to_string_lossy().to_string(), window, cx);
                        });
                        this.save_settings(cx);
                    })
                    .ok();
                })
                .detach();
            }));

        let destinations = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(div().text_xs().child(tr("Servidor RTMP", "RTMP server")))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.server).disabled(running)),
                    )
                    .child(popular_streams),
            )
            .child(
                div()
                    .text_xs()
                    .child(tr("Clave de transmisión", "Stream key")),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.key).disabled(running)),
                    )
                    .child(get_stream_key),
            )
            .child(div().text_xs().child(tr("Archivo FLV", "FLV file")))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.recording).disabled(running)),
                    )
                    .child(choose_recording),
            );

        let ready = |mode: OutputMode| {
            !running
                && mode.ready(
                    &self.server.read(cx).value(),
                    &self.recording.read(cx).value(),
                )
        };
        let stream = Button::new("start-stream")
            .w_full()
            .primary()
            .label(tr("Iniciar transmisión", "Start streaming"))
            .disabled(!ready(OutputMode::Stream))
            .on_click(cx.listener(|this, _, _, cx| this.start_output(OutputMode::Stream, cx)));
        let record = Button::new("start-recording")
            .w_full()
            .primary()
            .label(tr("Iniciar grabación", "Start recording"))
            .disabled(!ready(OutputMode::Record))
            .on_click(cx.listener(|this, _, _, cx| this.start_output(OutputMode::Record, cx)));
        let both = Button::new("start-stream-and-record")
            .w_full()
            .primary()
            .label(tr("Transmitir y grabar", "Stream and record"))
            .disabled(!ready(OutputMode::Both))
            .on_click(cx.listener(|this, _, _, cx| this.start_output(OutputMode::Both, cx)));
        let stop = Button::new("stop-live")
            .w_full()
            .label(tr("Detener", "Stop"))
            .disabled(!running || self.outputs.stopping())
            .on_click(cx.listener(|this, _, _, cx| this.stop_output(cx)));

        let controls = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(stream)
            .child(record)
            .child(both)
            .child(stop)
            .child(div().text_xs().child(tr(
                "Usa un nombre nuevo para cada grabación.",
                "Use a new filename for each recording.",
            )));

        (destinations, controls)
    }

    fn start_output(&mut self, mode: OutputMode, cx: &mut Context<Self>) {
        if !mode.ready(
            &self.server.read(cx).value(),
            &self.recording.read(cx).value(),
        ) {
            return;
        }
        let streaming = mode != OutputMode::Record;
        let recording = mode != OutputMode::Stream;
        let server = streaming
            .then(|| self.server.read(cx).value().trim().to_string())
            .filter(|s| !s.is_empty());
        let recording_path = recording
            .then(|| self.recording.read(cx).value().trim().to_string())
            .filter(|s| !s.is_empty());
        let options = SessionOptions {
            source: self.editor.capture(),
            server,
            key: if streaming {
                self.key.read(cx).value().to_string()
            } else {
                String::new()
            },
            recording: recording_path.map(Into::into),
            ..self.quality.clone()
        };

        match self.outputs.start(mode, || {
            // Only an accepted launch may release the standalone capture owner.
            self.preview = None;
            self.preview_key = None;
            self.preview_generation = 0;
            self.preview_error = None;
            Session::start_with_preview(options)
        }) {
            Ok(true) => self.message = PanelMessage::Starting,
            Ok(false) => return,
            Err(error) => self.message = PanelMessage::Stopped(error.to_string()),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{OutputMode, Outputs};

    #[test]
    fn duplicate_start_is_rejected_until_the_stopped_worker_is_joined() {
        let mut outputs = Outputs::default();
        assert!(outputs.start(OutputMode::Record, || Ok(42)).unwrap());
        assert!(
            !outputs
                .start(OutputMode::Both, || panic!("duplicate start"))
                .unwrap()
        );
        assert_eq!(outputs.request_stop(), Some(&42));
        assert!(outputs.request_stop().is_none());
        assert!(
            !outputs
                .start(OutputMode::Stream, || panic!("still stopping"))
                .unwrap()
        );
        assert!(outputs.stopping());
        let mut joined = false;
        outputs.finish(|session| {
            assert_eq!(*session, 42);
            joined = true;
        });
        assert!(joined);
        assert!(!outputs.stopping());
        assert!(outputs.start(OutputMode::Stream, || Ok(7)).unwrap());
    }

    #[test]
    fn failed_start_allows_retry_and_invalidates_pending_path() {
        let mut outputs = Outputs::default();
        let ticket = outputs.open_picker().unwrap();
        assert!(
            outputs
                .start(OutputMode::Record, || anyhow::bail!("failed"))
                .is_err()
        );
        assert!(!outputs.accept_path(ticket));
        assert!(outputs.start(OutputMode::Record, || Ok(())).unwrap());
    }

    #[test]
    fn picker_cannot_overwrite_a_newer_choice_edit_or_completed_session() {
        let mut outputs = Outputs::default();
        let first = outputs.open_picker().unwrap();
        let second = outputs.open_picker().unwrap();
        assert!(!outputs.accept_path(first));
        assert!(outputs.accept_path(second));
        assert!(!outputs.accept_path(second));
        let before_edit = outputs.open_picker().unwrap();
        outputs.invalidate_picker();
        assert!(!outputs.accept_path(before_edit));
        let before_session = outputs.open_picker().unwrap();
        outputs.start(OutputMode::Both, || Ok(())).unwrap();
        assert!(outputs.open_picker().is_none());
        outputs.finish(|_| {});
        assert!(!outputs.accept_path(before_session));
    }

    #[test]
    fn recording_badge_displays_elapsed_time() {
        assert_eq!(OutputMode::Record.badge(3662), "REC  01:01:02");
    }

    #[test]
    fn explicit_outputs_require_every_selected_destination() {
        assert!(!OutputMode::Both.ready("server", ""));
        assert!(!OutputMode::Both.ready(" ", "file"));
        assert!(OutputMode::Both.ready("server", "file"));
        assert!(OutputMode::Stream.ready("server", ""));
        assert!(OutputMode::Record.ready("", "file"));
    }
}
