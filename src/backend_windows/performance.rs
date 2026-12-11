//! Bounded measurements for the explicit GPU preview benchmark.

use serde::Serialize;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BenchmarkOptions {
    pub seconds: u32,
    pub width: u32,
    pub height: u32,
}

impl BenchmarkOptions {
    pub const FPS: u32 = 60;
    pub const WARMUP_SECONDS: u32 = 1;

    /// Parse only the arguments after `--windows-preview-benchmark`.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            seconds: 5,
            width: 1280,
            height: 720,
        };
        let mut seconds_seen = false;
        let mut size_seen = false;
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--seconds" => {
                    if seconds_seen {
                        return Err("Duplicate --seconds".into());
                    }
                    seconds_seen = true;
                    options.seconds = decimal(args.next().ok_or("Missing value for --seconds")?)?;
                    if !(1..=60).contains(&options.seconds) {
                        return Err("--seconds must be between 1 and 60".into());
                    }
                }
                "--size" => {
                    if size_seen {
                        return Err("Duplicate --size".into());
                    }
                    size_seen = true;
                    let value = args.next().ok_or("Missing value for --size")?;
                    let (width, height) =
                        value.split_once('x').ok_or("--size must be WIDTHxHEIGHT")?;
                    options.width = decimal(width)?;
                    options.height = decimal(height)?;
                    if !(320..=3840).contains(&options.width)
                        || !(180..=2160).contains(&options.height)
                    {
                        return Err("--size requires width 320..3840 and height 180..2160".into());
                    }
                }
                other => return Err(format!("Unknown benchmark argument: {other}")),
            }
        }
        Ok(options)
    }
}

fn decimal(value: &str) -> Result<u32, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("Expected a decimal integer: {value}"));
    }
    value
        .parse()
        .map_err(|_| format!("Integer is out of range: {value}"))
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ResourceSample {
    pub cpu_time_100ns: Option<u64>,
    pub working_set_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
    pub gpu_local_usage_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PoolSample {
    pub texture_allocations: u64,
    pub frames_rendered: u64,
    pub pool_exhaustions: u64,
    pub current_capacity: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Distribution {
    pub samples: usize,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
}

struct Samples {
    values: Vec<Duration>,
    limit: usize,
    dropped: u64,
}

impl Samples {
    fn new(limit: usize) -> Self {
        Self {
            values: Vec::with_capacity(limit),
            limit,
            dropped: 0,
        }
    }
    fn push(&mut self, value: Duration) {
        if self.values.len() < self.limit {
            self.values.push(value);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
    fn distribution(&mut self) -> Option<Distribution> {
        if self.values.is_empty() {
            return None;
        }
        self.values.sort_unstable();
        let percentile = |percent: usize| {
            let index = (self.values.len() * percent).div_ceil(100) - 1;
            self.values[index].as_secs_f64() * 1000.0
        };
        Some(Distribution {
            samples: self.values.len(),
            p50: percentile(50),
            p95: percentile(95),
            p99: percentile(99),
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BenchmarkEnvironment {
    pub gpui_window_active: bool,
    pub gpui_power_mode: String,
    pub gpui_thermal_state: String,
}

/// All native counter inputs are supplied by the caller; this module performs no FFI.
#[derive(Debug, Serialize)]
pub struct BenchmarkReport {
    pub workload: &'static str,
    pub adapter: String,
    pub inactive_frame_limit_disabled: bool,
    pub initial_environment: Option<BenchmarkEnvironment>,
    pub final_environment: Option<BenchmarkEnvironment>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub target_duration_seconds: u32,
    pub warmup_seconds: u32,
    pub duration_seconds: f64,
    pub frames_generated: u64,
    pub frames_presented: u64,
    pub presented_fps: Option<f64>,
    pub frame_interval_ms: Option<Distribution>,
    pub submit_wall_ms: Option<Distribution>,
    pub gpu_work_ms: Option<Distribution>,
    pub skipped_ticks: u64,
    pub pool_capacity: usize,
    pub pool_exhaustions: Option<u64>,
    pub texture_allocations_during_measurement: Option<u64>,
    pub native_frames_rendered: Option<u64>,
    pub cpu_percent_one_core: Option<f64>,
    pub initial_resources: ResourceSample,
    pub final_resources: ResourceSample,
    pub gpu_utilization_percent: Option<f64>,
    pub av_drift_ms: Option<f64>,
    pub dropped_interval_samples: u64,
    pub dropped_submit_samples: u64,
    pub dropped_gpu_samples: u64,
    pub clock_regressions: u64,
    pub counter_regressions: u64,
}

pub struct BenchmarkRecorder {
    options: BenchmarkOptions,
    start: Duration,
    initial_resources: ResourceSample,
    initial_pool: PoolSample,
    last_presented: Option<Duration>,
    intervals: Samples,
    submit: Samples,
    gpu: Samples,
    generated: u64,
    presented: u64,
    skipped: u64,
    clock_regressions: u64,
}

impl BenchmarkRecorder {
    /// Start after warm-up. Every timestamp must use the same caller-owned origin.
    pub fn new(
        options: BenchmarkOptions,
        start: Duration,
        resources: ResourceSample,
        pool: PoolSample,
    ) -> Self {
        // The hard ceiling remains bounded even for directly constructed options.
        let limit = options.seconds.clamp(1, 60) as usize * BenchmarkOptions::FPS as usize + 2;
        Self {
            options,
            start,
            initial_resources: resources,
            initial_pool: pool,
            last_presented: None,
            intervals: Samples::new(limit),
            submit: Samples::new(limit),
            gpu: Samples::new(limit),
            generated: 0,
            presented: 0,
            skipped: 0,
            clock_regressions: 0,
        }
    }

    /// `at` is the successful presentation completion time. Submission wall time
    /// includes Present waiting; it is distinct from process CPU and GPU work time.
    pub fn record_frame(
        &mut self,
        at: Duration,
        submit_wall: Duration,
        generated: bool,
        presented: bool,
        skipped_ticks: u64,
        gpu_work: Option<Duration>,
    ) {
        self.generated = self.generated.saturating_add(u64::from(generated));
        self.presented = self.presented.saturating_add(u64::from(presented));
        self.skipped = self.skipped.saturating_add(skipped_ticks);
        self.submit.push(submit_wall);
        if let Some(gpu_work) = gpu_work {
            self.gpu.push(gpu_work);
        }
        if at < self.start || self.last_presented.is_some_and(|last| at < last) {
            self.clock_regressions = self.clock_regressions.saturating_add(1);
        } else if presented {
            if let Some(last) = self.last_presented {
                self.intervals.push(at - last);
            }
            self.last_presented = Some(at);
        }
    }

    pub fn finish(
        mut self,
        end: Duration,
        resources: ResourceSample,
        pool: PoolSample,
        adapter: String,
    ) -> BenchmarkReport {
        let duration = end.checked_sub(self.start).unwrap_or_else(|| {
            self.clock_regressions = self.clock_regressions.saturating_add(1);
            Duration::ZERO
        });
        let duration_seconds = duration.as_secs_f64();
        let mut counter_regressions = 0;
        let cpu_delta = match (
            self.initial_resources.cpu_time_100ns,
            resources.cpu_time_100ns,
        ) {
            (Some(before), Some(after)) => counter_delta(before, after, &mut counter_regressions),
            _ => None,
        };
        let cpu_percent_one_core = cpu_delta
            .filter(|_| !duration.is_zero())
            .map(|delta| 100.0 * delta as f64 / 10_000_000.0 / duration_seconds);
        let pool_exhaustions = counter_delta(
            self.initial_pool.pool_exhaustions,
            pool.pool_exhaustions,
            &mut counter_regressions,
        );
        let allocations = counter_delta(
            self.initial_pool.texture_allocations,
            pool.texture_allocations,
            &mut counter_regressions,
        );
        let native_frames_rendered = counter_delta(
            self.initial_pool.frames_rendered,
            pool.frames_rendered,
            &mut counter_regressions,
        );
        BenchmarkReport {
            workload: "GPU_test_frames",
            adapter,
            inactive_frame_limit_disabled: false,
            initial_environment: None,
            final_environment: None,
            width: self.options.width,
            height: self.options.height,
            fps: BenchmarkOptions::FPS,
            target_duration_seconds: self.options.seconds,
            warmup_seconds: BenchmarkOptions::WARMUP_SECONDS,
            duration_seconds,
            frames_generated: self.generated,
            frames_presented: self.presented,
            presented_fps: (!duration.is_zero()).then(|| self.presented as f64 / duration_seconds),
            frame_interval_ms: self.intervals.distribution(),
            submit_wall_ms: self.submit.distribution(),
            gpu_work_ms: self.gpu.distribution(),
            skipped_ticks: self.skipped,
            pool_capacity: pool.current_capacity,
            pool_exhaustions,
            texture_allocations_during_measurement: allocations,
            native_frames_rendered,
            cpu_percent_one_core,
            initial_resources: self.initial_resources,
            final_resources: resources,
            gpu_utilization_percent: None,
            av_drift_ms: None,
            dropped_interval_samples: self.intervals.dropped,
            dropped_submit_samples: self.submit.dropped,
            dropped_gpu_samples: self.gpu.dropped,
            clock_regressions: self.clock_regressions,
            counter_regressions,
        }
    }
}

fn counter_delta(before: u64, after: u64, regressions: &mut u64) -> Option<u64> {
    after.checked_sub(before).or_else(|| {
        *regressions = regressions.saturating_add(1);
        None
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).into()).collect()
    }

    #[test]
    fn parser_accepts_defaults_and_explicit_limits() {
        assert_eq!(
            BenchmarkOptions::parse(&[]).unwrap(),
            BenchmarkOptions {
                seconds: 5,
                width: 1280,
                height: 720
            }
        );
        assert_eq!(
            BenchmarkOptions::parse(&args(&["--size", "3840x2160", "--seconds", "60"])).unwrap(),
            BenchmarkOptions {
                seconds: 60,
                width: 3840,
                height: 2160
            }
        );
        assert_eq!(
            BenchmarkOptions::parse(&args(&["--seconds", "1", "--size", "320x180"]))
                .unwrap()
                .seconds,
            1
        );
    }

    #[test]
    fn parser_rejects_every_explicit_invalid_or_duplicate_argument() {
        for values in [
            vec!["--seconds"],
            vec!["--seconds", "0"],
            vec!["--seconds", "61"],
            vec!["--seconds", "+1"],
            vec!["--seconds", "1.5"],
            vec!["--seconds", "99999999999999999999"],
            vec!["--size"],
            vec!["--size", "319x180"],
            vec!["--size", "320x179"],
            vec!["--size", "3841x2160"],
            vec!["--size", "3840x2161"],
            vec!["--size", "320X180"],
            vec!["--size", "320x180x2"],
            vec!["--size", "x180"],
            vec!["--size", "320x"],
            vec!["--seconds", "1", "--seconds", "2"],
            vec!["--size", "320x180", "--size", "640x360"],
            vec!["--unknown"],
            vec!["--seconds=1"],
            vec!["extra"],
        ] {
            assert!(
                BenchmarkOptions::parse(&args(&values)).is_err(),
                "accepted {values:?}"
            );
        }
    }

    fn resources(cpu: Option<u64>) -> ResourceSample {
        ResourceSample {
            cpu_time_100ns: cpu,
            ..ResourceSample::default()
        }
    }

    #[test]
    fn report_uses_actual_intervals_submit_wall_and_one_core_cpu() {
        let options = BenchmarkOptions::parse(&args(&["--seconds", "1"])).unwrap();
        let mut recorder = BenchmarkRecorder::new(
            options,
            Duration::ZERO,
            resources(Some(10)),
            PoolSample::default(),
        );
        for millis in [10, 30, 60, 100] {
            recorder.record_frame(
                Duration::from_millis(millis),
                Duration::from_millis(3),
                true,
                true,
                1,
                Some(Duration::from_millis(2)),
            );
        }
        let report = recorder.finish(
            Duration::from_millis(100),
            resources(Some(2_000_010)),
            PoolSample {
                texture_allocations: 2,
                frames_rendered: 4,
                pool_exhaustions: 1,
                current_capacity: 3,
            },
            "test adapter".into(),
        );
        assert_eq!(report.frames_generated, 4);
        assert_eq!(report.frames_presented, 4);
        assert_eq!(report.skipped_ticks, 4);
        assert_eq!(report.cpu_percent_one_core, Some(200.0));
        assert_eq!(report.presented_fps, Some(40.0));
        let intervals = report.frame_interval_ms.unwrap();
        assert_eq!(
            (
                intervals.samples,
                intervals.p50,
                intervals.p95,
                intervals.p99
            ),
            (3, 30.0, 40.0, 40.0)
        );
        assert_eq!(report.submit_wall_ms.unwrap().p50, 3.0);
        assert_eq!(report.gpu_work_ms.unwrap().p50, 2.0);
        assert_eq!(report.texture_allocations_during_measurement, Some(2));
        assert_eq!(report.pool_exhaustions, Some(1));
        assert_eq!(report.pool_capacity, 3);
        assert_eq!(report.gpu_utilization_percent, None);
        assert_eq!(report.av_drift_ms, None);
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["workload"], "GPU_test_frames");
        assert_eq!(json["gpu_utilization_percent"], serde_json::Value::Null);
        assert_eq!(
            json["initial_resources"]["gpu_local_usage_bytes"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn empty_regressed_clocks_and_counters_remain_unknown() {
        let mut recorder = BenchmarkRecorder::new(
            BenchmarkOptions::parse(&[]).unwrap(),
            Duration::from_secs(10),
            resources(Some(30)),
            PoolSample {
                frames_rendered: 9,
                texture_allocations: 9,
                pool_exhaustions: 9,
                current_capacity: 3,
            },
        );
        recorder.record_frame(
            Duration::from_secs(9),
            Duration::ZERO,
            false,
            false,
            0,
            None,
        );
        let report = recorder.finish(
            Duration::from_secs(8),
            resources(Some(20)),
            PoolSample::default(),
            "test".into(),
        );
        assert_eq!(report.duration_seconds, 0.0);
        assert_eq!(report.cpu_percent_one_core, None);
        assert_eq!(report.presented_fps, None);
        assert_eq!(report.frame_interval_ms, None);
        assert_eq!(report.gpu_work_ms, None);
        assert_eq!(report.pool_exhaustions, None);
        assert_eq!(report.texture_allocations_during_measurement, None);
        assert!(report.clock_regressions > 0);
        assert_eq!(report.counter_regressions, 4);
        serde_json::to_string(&report).unwrap();
        let empty = BenchmarkRecorder::new(
            BenchmarkOptions::parse(&[]).unwrap(),
            Duration::ZERO,
            ResourceSample::default(),
            PoolSample::default(),
        )
        .finish(
            Duration::ZERO,
            ResourceSample::default(),
            PoolSample::default(),
            "test".into(),
        );
        assert_eq!(empty.submit_wall_ms, None);
    }

    #[test]
    fn measurements_are_bounded_without_changing_frame_counts() {
        let mut recorder = BenchmarkRecorder::new(
            BenchmarkOptions::parse(&args(&["--seconds", "1"])).unwrap(),
            Duration::ZERO,
            ResourceSample::default(),
            PoolSample::default(),
        );
        for i in 0..100 {
            recorder.record_frame(
                Duration::from_millis(i),
                Duration::from_millis(1),
                true,
                true,
                0,
                Some(Duration::from_millis(2)),
            );
        }
        let report = recorder.finish(
            Duration::from_secs(1),
            ResourceSample::default(),
            PoolSample::default(),
            "test".into(),
        );
        assert_eq!(report.frames_presented, 100);
        assert_eq!(report.submit_wall_ms.unwrap().samples, 62);
        assert_eq!(report.dropped_submit_samples, 38);
        assert_eq!(report.dropped_interval_samples, 37);
        assert_eq!(report.dropped_gpu_samples, 38);
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn failed_attempts_do_not_create_presentation_intervals_or_frame_counts() {
        let mut recorder = BenchmarkRecorder::new(
            BenchmarkOptions::parse(&[]).unwrap(),
            Duration::ZERO,
            ResourceSample::default(),
            PoolSample::default(),
        );
        recorder.record_frame(
            Duration::from_millis(10),
            Duration::from_millis(1),
            true,
            true,
            0,
            None,
        );
        recorder.record_frame(
            Duration::from_millis(20),
            Duration::from_millis(2),
            false,
            false,
            0,
            None,
        );
        recorder.record_frame(
            Duration::from_millis(40),
            Duration::from_millis(3),
            true,
            true,
            2,
            None,
        );
        let report = recorder.finish(
            Duration::from_secs(1),
            ResourceSample::default(),
            PoolSample::default(),
            "test".into(),
        );
        assert_eq!(report.frames_generated, 2);
        assert_eq!(report.frames_presented, 2);
        assert_eq!(report.skipped_ticks, 2);
        assert_eq!(report.submit_wall_ms.unwrap().samples, 3);
        assert_eq!(report.frame_interval_ms.unwrap().samples, 1);
        assert_eq!(report.frame_interval_ms.unwrap().p50, 30.0);
        assert_eq!(report.gpu_work_ms, None);
        assert_eq!(report.cpu_percent_one_core, None);
    }
}
