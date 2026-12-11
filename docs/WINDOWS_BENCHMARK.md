# Windows Preview Benchmark

```powershell
midulive --windows-preview-benchmark --seconds 5 --size 1280x720
```

The explicit benchmark measures the implemented GPU test-frame preview. It does not measure desktop capture, camera capture, composition, encoding, streaming or audio. The workload is reported as `GPU_test_frames`; width and height identify the rendered texture, independently of the window viewport.

The default measurement lasts five seconds after one fixed second of warm-up, targeting 60 fps. `--seconds` accepts decimal integers from 1 through 60. `--size` accepts `WIDTHxHEIGHT`, with width 320–3840 and height 180–2160. Duplicate, missing, malformed, unknown and out-of-range arguments fail explicitly. The pure `BenchmarkOptions::parse` API receives only arguments following `--windows-preview-benchmark`.

The parent starts `BenchmarkRecorder` after warm-up and supplies monotonic `Duration` observations relative to a common origin. Each frame records successful generation/presentation separately, submission wall duration, skipped pacing ticks and optional native GPU work duration. Finish supplies the final resource and pool snapshots plus the actual adapter description.

The benchmark disables GPUI's inactive-window frame limit only for its own window. Normal preview policy, OS focus, OS power settings, and the GPUI low-power/thermal limits are unchanged. The report records `inactive_frame_limit_disabled` plus initial/final GPUI active, power and thermal states; these GPUI states are not GPU temperature/utilization sensors. This makes background scheduling an explicit measurement condition rather than an unexplained resolution penalty.

The JSON report distinguishes these measurements:

- `frame_interval_ms` measures elapsed time between successful presentations, excluding the first presentation because there is no prior measured frame.
- `submit_wall_ms` measures the wall time of the submit/present operation, including any waiting inside Present. It is not process CPU time.
- `gpu_work_ms` contains only completed, available native GPU timing samples; absent samples remain `null`.
- Distributions report nearest-rank p50, p95 and p99 plus retained sample counts. Each series reserves `seconds * 60 + 2` entries once, accepts no growth and reports excess observations in its corresponding `dropped_*_samples` field. Frame counters continue counting after sample storage fills.
- `cpu_percent_one_core` equals 100 times the process CPU-time increase divided by measured wall time. Multiple active cores can exceed 100 percent. Missing snapshots, regressed counters or zero measurement duration yield `null`.
- `initial_resources` and `final_resources` expose optional process working-set, process private-memory and local GPU-memory usage in bytes. GPU memory usage is not GPU utilization.
- Pool allocation, rendering and exhaustion counts are measurement-phase deltas; `pool_capacity` is the final capacity. Decreasing counters yield `null` and increment `counter_regressions` instead of wrapping. Clock regressions are counted and excluded from frame-interval sampling.
- `gpu_utilization_percent` and `av_drift_ms` remain explicitly `null`: utilization telemetry and an audio/video pipeline are not implemented by this workload.

The report includes requested duration and actual measured duration. There is no fabricated pass/fail performance threshold. Hardware, workload and duration must match before comparisons are meaningful; these measurements do not establish Mac/Windows performance parity. See [recorded measurements](benchmarks/README.md) for local development-profile samples and their limitations.

Pure deterministic checks:

```powershell
cargo test --bin midulive windows_performance:: --locked --offline
```
