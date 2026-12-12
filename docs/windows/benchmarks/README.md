# Windows GPU Preview Measurements

These are in-session engineering samples, not production performance guarantees or a Mac/Windows comparison.

- OS: Windows 10 Pro 10.0.19045, x86-64.
- GPU: NVIDIA GeForce GTX 1080.
- Build: `cargo build --locked --offline`, development profile; application optimization level 1, dependencies level 2.
- Workload: alternating GPU-cleared BGRA test frames, three reusable source textures, GPU-to-GPU copy, native child swap-chain presentation within GPUI. No capture, composition of real scenes, encoding, networking or audio.
- Duration: one second warm-up followed by five measured seconds per sample, target 60 fps.
- Rendering resolution is fixed independently of the default GPUI window viewport. All runs use the same default window size; DPI/display/OS scheduling can still affect results.
- The explicit benchmark disables only GPUI's inactive-window frame limit. Low-power/thermal policies and system settings remain untouched.

## Controlled Benchmark Samples

| Render size | Presented FPS | Frame interval p95 | CPU, one-core normalization | New textures after warm-up | Pool exhaustion |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1280x720 | 60.15 | 17.71 ms | 11.86% | 0 | 0 |
| 1920x1080 | 60.13 | 17.49 ms | 11.86% | 0 | 0 |

Raw reports: [720p](../../benchmarks/windows-preview-1280x720.json), [1080p](../../benchmarks/windows-preview-1920x1080.json).

Both controlled samples reported an active GPUI window, `HighPower`, and GPUI thermal state `Nominal` at measurement start/end. The latter is GPUI's scheduling state, not a measured GPU temperature. Each measured period presented 301 frames; short-window boundary counting can make reported FPS slightly greater than the nominal 60. Frame intervals, sample counts and actual duration are available in the raw reports.

CPU is the increase in current-process kernel plus user time divided by measured wall time, with 100% representing one busy logical core. It is not normalized to the whole machine. Process working set/private committed memory and current-process local GPU memory are real OS/driver snapshots, not GPU-utilization percentages. GPU execution time, GPU utilization and A/V drift are unavailable and remain `null`.

No per-frame texture allocations or pool exhaustion occurred during either measured interval. These samples establish those observed properties only; they do not establish a global memory bound across retained resize generations or performance parity with a completed streaming pipeline.

## Initial Scheduling Investigation

The `*-default-throttle.json` files preserve earlier samples before the benchmark controlled GPUI's inactive-window limit: approximately 58.55 FPS at 720p and 30.18 FPS at 1080p. These earlier reports did not record active/power/thermal state, so they are not a controlled resolution comparison and cannot establish a GPU bottleneck or a proven root cause.

Source inspection found GPUI's default inactive/low-power interval is about 33.33 ms, applied before frame callbacks. Native submission in the 30-FPS sample was under a millisecond, so a double blocking-vsync explanation was not supported. The benchmark now declares its inactive-limit policy and records scheduling context. Controlled samples above reached approximately 60 FPS without changing native vsync or forcing OS focus.

One initial consecutive 1080p invocation closed early with GPUI invalid-window-handle messages and returned failure instead of emitting a partial successful report. An isolated repeat and the final controlled executions completed. The early-close cause was not established and is not silently attributed to GPU load or fixed by a retry loop.

## Reproduce

```powershell
cargo build --locked
.\target\debug\midulive.exe --windows-preview-benchmark --seconds 5 --size 1280x720
.\target\debug\midulive.exe --windows-preview-benchmark --seconds 5 --size 1920x1080
```

The command emits one JSON report on stdout. Startup diagnostics go to stderr and the normal log. Early closure, timeout or native failure returns a nonzero exit code; the command does not invent a performance pass/fail threshold. Use matching build profile, hardware and workload for comparisons; release-profile and Mac runtime measurements remain separate work.
