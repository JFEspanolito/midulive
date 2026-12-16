//! Windows diagnostic host exercising the frame foundations without a streaming engine.
use crate::windows_engine::{
    capture::FrameSlot,
    gpu::{GpuStats, Renderer},
    sys,
};
use crate::windows_performance::{
    BenchmarkEnvironment, BenchmarkOptions, BenchmarkRecorder, BenchmarkReport, PoolSample,
    ResourceSample,
};
use gpui_kit::{prelude::*, *};
use platform_windows::{GpuFrame, GpuPreview};
use raw_window_handle::HasWindowHandle;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

fn resource_sample(native: &GpuPreview) -> ResourceSample {
    let sample = native.performance_snapshot();
    ResourceSample {
        cpu_time_100ns: sample.cpu_time_100ns,
        working_set_bytes: sample.working_set_bytes,
        private_bytes: sample.private_bytes,
        gpu_local_usage_bytes: sample.gpu_local_usage_bytes,
    }
}

fn pool_sample(native: &GpuPreview) -> PoolSample {
    let sample = native.frame_pool_stats();
    PoolSample {
        texture_allocations: sample.texture_allocations,
        frames_rendered: sample.frames_rendered,
        pool_exhaustions: sample.pool_exhaustions,
        current_capacity: sample.current_capacity,
    }
}

struct BenchmarkRun {
    options: BenchmarkOptions,
    origin: Instant,
    warmup_started: Option<Instant>,
    measurement_started: Option<Instant>,
    recorder: Option<BenchmarkRecorder>,
    report: Rc<RefCell<Option<BenchmarkReport>>>,
    adapter: String,
    initial_environment: Option<BenchmarkEnvironment>,
}

fn benchmark_environment(window: &Window, cx: &App) -> BenchmarkEnvironment {
    BenchmarkEnvironment {
        gpui_window_active: window.is_window_active(),
        gpui_power_mode: format!("{:?}", cx.power_mode()),
        gpui_thermal_state: format!("{:?}", cx.thermal_state()),
    }
}

impl BenchmarkRun {
    fn prepare(&mut self, native: &GpuPreview, now: Instant) -> bool {
        if self.recorder.is_none()
            && self.measurement_started.is_none()
            && self
                .warmup_started
                .is_some_and(|start| now.saturating_duration_since(start) >= Duration::from_secs(1))
        {
            self.measurement_started = Some(now);
            self.recorder = Some(BenchmarkRecorder::new(
                self.options.clone(),
                now.saturating_duration_since(self.origin),
                resource_sample(native),
                pool_sample(native),
            ));
            return true;
        }
        false
    }

    fn observe(
        &mut self,
        native: &GpuPreview,
        now: Instant,
        submit_wall: Duration,
        generated: bool,
        presented: bool,
        skipped: u64,
    ) -> bool {
        if presented && self.warmup_started.is_none() {
            self.warmup_started = Some(now);
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.record_frame(
                now.saturating_duration_since(self.origin),
                submit_wall,
                generated,
                presented,
                skipped,
                None,
            );
        }
        if self.measurement_started.is_some_and(|start| {
            now.saturating_duration_since(start)
                >= Duration::from_secs(u64::from(self.options.seconds))
        }) {
            if let Some(recorder) = self.recorder.take() {
                *self.report.borrow_mut() = Some(recorder.finish(
                    now.saturating_duration_since(self.origin),
                    resource_sample(native),
                    pool_sample(native),
                    self.adapter.clone(),
                ));
            }
            return true;
        }
        false
    }
}

struct Preview {
    native: Option<GpuPreview>,
    frames: u32,
    smoke: bool,
    failed: Rc<Cell<bool>>,
    presented: Rc<Cell<u32>>,
    slot: FrameSlot<GpuFrame>,
    generation: u64,
    last_tick: Option<u64>,
    dimensions: (u32, u32),
    benchmark: Option<BenchmarkRun>,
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
        let (render_width, render_height) = self
            .benchmark
            .as_ref()
            .map(|run| (run.options.width, run.options.height))
            .unwrap_or((width, height));
        if let Some(benchmark) = &mut self.benchmark {
            if benchmark.prepare(native, Instant::now()) {
                benchmark.initial_environment = Some(benchmark_environment(window, cx));
            }
        }
        let submit_started = Instant::now();
        let (mut generated, mut skipped_ticks) = (false, 0);
        let color = if self.frames % 120 < 60 {
            [0.08, 0.36, 0.65, 1.0]
        } else {
            [0.08, 0.55, 0.35, 1.0]
        };
        let render = (|| -> anyhow::Result<bool> {
            if width == 0 || height == 0 {
                return Ok(false);
            }
            let (tick, _, _) = sys::video_ticks(Instant::now(), 60);
            if self.last_tick != Some(tick) || self.dimensions != (render_width, render_height) {
                if let Some(frame) =
                    native.render_frame(render_width, render_height, color, sys::now_ns())?
                {
                    generated = true;
                    skipped_ticks = self
                        .last_tick
                        .map(|previous| tick.saturating_sub(previous).saturating_sub(1))
                        .unwrap_or(0);
                    self.slot.publish(frame);
                    self.last_tick = Some(tick);
                    self.dimensions = (render_width, render_height);
                }
            }
            let Some((frame, generation)) = self.slot.wait_newer(self.generation, Duration::ZERO)
            else {
                return Ok(false);
            };
            let presented = if self.benchmark.is_some() {
                native.present_frame_in_rect(
                    (16.0 * scale) as i32,
                    (76.0 * scale) as i32,
                    width,
                    height,
                    &frame,
                )?
            } else {
                native.present_frame((16.0 * scale) as i32, (76.0 * scale) as i32, &frame)?
            };
            if presented {
                self.generation = generation;
                return Ok(true);
            }
            Ok(false)
        })();
        let submit_finished = Instant::now();
        let benchmark_done = render.is_ok()
            && self.benchmark.as_mut().is_some_and(|benchmark| {
                benchmark.observe(
                    native,
                    submit_finished,
                    submit_finished.saturating_duration_since(submit_started),
                    generated,
                    matches!(render, Ok(true)),
                    skipped_ticks,
                )
            });
        if let Err(error) = &render {
            self.failed.set(true);
            log::error!("GPU preview failed: {error}");
            cx.quit();
        } else if matches!(render, Ok(true)) {
            self.frames += 1;
            self.presented.set(self.frames);
            if self.smoke && self.frames >= 3 {
                log::info!(
                    "Windows GPU preview smoke passed: {} frames presented",
                    self.frames
                );
                cx.quit();
            }
        }
        if benchmark_done {
            if let Some(benchmark) = &self.benchmark {
                if let Some(report) = benchmark.report.borrow_mut().as_mut() {
                    report.inactive_frame_limit_disabled = true;
                    report.initial_environment = benchmark.initial_environment.clone();
                    report.final_environment = Some(benchmark_environment(window, cx));
                }
            }
            cx.quit();
        }
        if render.is_ok()
            && width > 0
            && height > 0
            && !benchmark_done
            && !(self.smoke && self.frames >= 3)
        {
            window.request_animation_frame();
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
    if arguments.is_empty() {
        crate::ui::run();
        return Ok(());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "--windows-live")
    {
        return crate::windows_live::run_cli(&arguments[1..]);
    }
    let benchmark = if arguments
        .first()
        .is_some_and(|argument| argument == "--windows-preview-benchmark")
    {
        Some(
            BenchmarkOptions::parse(&arguments[1..])
                .map_err(|error| anyhow::anyhow!("Invalid benchmark arguments: {error}"))?,
        )
    } else {
        None
    };
    let smoke = match arguments.as_slice() {
        [] => false,
        [argument] if argument == "--windows-preview-smoke" => true,
        [argument] if argument == "--help" || argument == "-h" => {
            println!(
                "Midulive Windows\n\nUsage: midulive [--windows-preview-smoke]\n\nNo arguments: open Windows live controls.\n--windows-preview-smoke  Present three hardware GPU frames and exit\n--help                   Show this help\n\nThe Mac CLI commands are not implemented on Windows."
            );
            println!(
                "\nBenchmark: midulive --windows-preview-benchmark [--seconds N] [--size WIDTHxHEIGHT]\nN: 1-60 seconds, default 5; size: 320x180 through 3840x2160, default 1280x720.\nIncludes one second of warm-up and emits a JSON report for GPU test frames only."
            );
            println!(
                "\nLive: midulive --windows-live [--record NEW.flv] [--rtmp rtmp[s]://server/app] [--seconds N] [--source desktop|test] [--audio system|mic|silence] [--size WIDTHxHEIGHT] [--fps 15|30|60]\nSet MIDULIVE_STREAM_KEY for CLI streaming; never put credentials in command arguments.\nAt least one output required; default duration 10 seconds, size 1280x720, 30 FPS.\nUses primary-desktop CPU readback and software H.264/AAC. No automatic reconnect."
            );
            return Ok(());
        }
        _ if benchmark.is_some() => false,
        _ => anyhow::bail!(
            "Windows currently provides the GPU preview only. Use --help for supported arguments."
        ),
    };
    let failed = Rc::new(Cell::new(false));
    let status = failed.clone();
    let presented = Rc::new(Cell::new(0));
    let presentation_status = presented.clone();
    let report: Rc<RefCell<Option<BenchmarkReport>>> = Rc::new(RefCell::new(None));
    let output_report = report.clone();
    gpui_kit::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            if let Some(options) = &benchmark {
                let watchdog = Duration::from_secs(u64::from(options.seconds) + 15);
                let report = report.clone();
                let failed = failed.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(watchdog).await;
                    cx.update(|cx| {
                        if report.borrow().is_none() {
                            failed.set(true);
                            log::error!(
                                "Windows benchmark timed out before completing its measurement"
                            );
                            cx.quit();
                        }
                    });
                })
                .detach();
            }
            let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
            let view_failed = failed.clone();
            let mut window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(480.), px(320.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Midulive - Windows GPU preview".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            if benchmark.is_some() {
                // Control the benchmark workload without forcing OS focus or changing normal preview policy.
                window_options.inactive_frame_interval = None;
            }
            let opened = gpui_kit::open_window(window_options, cx, move |window, cx| {
                let native = HasWindowHandle::window_handle(window)
                    .map_err(|error| anyhow::anyhow!("Window handle unavailable: {error}"))
                    .and_then(|handle| GpuPreview::attach(handle).map_err(Into::into));
                let native = match native {
                    Ok(native) => {
                        let stats = native
                            .adapter_info()
                            .map(GpuStats::from_adapter)
                            .unwrap_or_default();
                        let name = match &stats.renderer {
                            Renderer::D3d11 { adapter } => adapter.name.as_str(),
                            _ => "unknown",
                        };
                        log::info!("Windows preview adapter: {name}");
                        Some(native)
                    }
                    Err(error) => {
                        view_failed.set(true);
                        log::error!("Could not create hardware GPU preview: {error:#}");
                        cx.quit();
                        None
                    }
                };
                let benchmark = benchmark.map(|options| BenchmarkRun {
                    options,
                    origin: Instant::now(),
                    warmup_started: None,
                    measurement_started: None,
                    recorder: None,
                    report,
                    adapter: native
                        .as_ref()
                        .and_then(|native| native.adapter_name().ok())
                        .unwrap_or_else(|| "unknown".into()),
                    initial_environment: None,
                });
                cx.new(|_| Preview {
                    native,
                    frames: 0,
                    smoke,
                    failed: view_failed,
                    presented,
                    slot: FrameSlot::default(),
                    generation: 0,
                    last_tick: None,
                    dimensions: (0, 0),
                    benchmark,
                })
            });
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
    if arguments
        .first()
        .is_some_and(|argument| argument == "--windows-preview-benchmark")
    {
        let report = output_report
            .borrow_mut()
            .take()
            .ok_or_else(|| anyhow::anyhow!("Benchmark closed before completing its measurement"))?;
        use std::io::Write;
        let mut output = std::io::stdout().lock();
        serde_json::to_writer(&mut output, &report)?;
        writeln!(output)?;
    }
    Ok(())
}
