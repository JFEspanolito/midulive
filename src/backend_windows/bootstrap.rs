//! Phase-one Windows diagnostic host. The streaming engine is deliberately not connected yet.
use gpui_kit::{prelude::*, *};
use platform_windows::GpuPreview;
use raw_window_handle::HasWindowHandle;
use std::{cell::Cell, rc::Rc};

struct Preview {
    native: Option<GpuPreview>,
    frames: u32,
    smoke: bool,
    failed: Rc<Cell<bool>>,
    presented: Rc<Cell<u32>>,
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(native) = self.native.as_mut() else {
            return div().child("GPU preview unavailable");
        };
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let width = ((f32::from(viewport.width) - 32.0).max(0.0) * scale) as u32;
        let height = ((f32::from(viewport.height) - 96.0).max(0.0) * scale) as u32;
        let color = if self.frames % 120 < 60 {
            [0.08, 0.36, 0.65, 1.0]
        } else {
            [0.08, 0.55, 0.35, 1.0]
        };
        if let Err(error) = native.draw(
            (16.0 * scale) as i32,
            (76.0 * scale) as i32,
            width,
            height,
            color,
        ) {
            self.failed.set(true);
            log::error!("GPU preview failed: {error}");
            cx.quit();
        } else if width > 0 && height > 0 {
            self.frames += 1;
            self.presented.set(self.frames);
            if self.smoke && self.frames >= 3 {
                log::info!(
                    "Windows GPU preview smoke passed: {} frames presented",
                    self.frames
                );
                cx.quit();
            } else {
                window.request_animation_frame();
            }
        }
        div()
            .size_full()
            .bg(rgb(0x151a22))
            .text_color(rgb(0xe4eaf2))
            .p_4()
            .child(div().text_lg().child(crate::i18n::tr(
                "Vista previa GPU de Windows",
                "Windows GPU preview",
            )))
            .child(div().child(crate::i18n::tr(
                "Captura y transmisión aún no disponibles.",
                "Capture and streaming are not available yet.",
            )))
    }
}

pub fn run() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let smoke = match arguments.as_slice() {
        [] => false,
        [argument] if argument == "--windows-preview-smoke" => true,
        [argument] if argument == "--help" || argument == "-h" => {
            println!(
                "Midulive Windows GPU preview\n\nUsage: midulive [--windows-preview-smoke]\n\n--windows-preview-smoke  Present three hardware GPU frames and exit\n--help                   Show this help\n\nCapture, streaming and the Mac CLI commands are not implemented on Windows yet."
            );
            return Ok(());
        }
        _ => anyhow::bail!(
            "Windows currently provides the GPU preview only. Use --help for supported arguments."
        ),
    };
    let failed = Rc::new(Cell::new(false));
    let status = failed.clone();
    let presented = Rc::new(Cell::new(0));
    let presentation_status = presented.clone();
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
            let view_failed = failed.clone();
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(480.), px(320.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Midulive - Windows GPU preview".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let native = HasWindowHandle::window_handle(window)
                        .map_err(|error| anyhow::anyhow!("Window handle unavailable: {error}"))
                        .and_then(|handle| GpuPreview::attach(handle).map_err(Into::into));
                    let native = match native {
                        Ok(native) => {
                            log::info!(
                                "Windows preview adapter: {}",
                                native.adapter_name().unwrap_or_else(|_| "unknown".into())
                            );
                            Some(native)
                        }
                        Err(error) => {
                            view_failed.set(true);
                            log::error!("Could not create hardware GPU preview: {error:#}");
                            cx.quit();
                            None
                        }
                    };
                    cx.new(|_| Preview {
                        native,
                        frames: 0,
                        smoke,
                        failed: view_failed,
                        presented,
                    })
                },
            );
            if let Err(error) = opened {
                failed.set(true);
                log::error!("Could not open Windows preview: {error:#}");
                cx.quit();
            }
            cx.activate(true);
        });
    anyhow::ensure!(!status.get(), "Windows GPU preview could not complete");
    anyhow::ensure!(
        !smoke || presentation_status.get() >= 3,
        "GPU preview closed before three frames were presented"
    );
    Ok(())
}
