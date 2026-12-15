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

impl LivePanel {
    pub(super) fn stop_output(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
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
            .on_click(cx.listener(|_, _, window, cx| {
                let directory = dirs::video_dir()
                    .or_else(dirs::home_dir)
                    .unwrap_or_default();
                let path = cx.prompt_for_new_path(&directory, Some("recording.flv"));
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(path))) = path.await else {
                        return;
                    };
                    this.update_in(cx, |this, window, cx| {
                        if this.session.as_ref().is_some_and(|s| s.status().running) {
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
            .disabled(!running)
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

        // Release the standalone duplication owner before the session takes capture.
        self.preview = None;
        self.preview_key = None;
        self.preview_generation = 0;
        self.preview_error = None;
        match Session::start_with_preview(options) {
            Ok(session) => {
                self.output_mode = Some(mode);
                self.session = Some(session);
                self.message = PanelMessage::Starting;
            }
            Err(error) => self.message = PanelMessage::Stopped(error.to_string()),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::OutputMode;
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
