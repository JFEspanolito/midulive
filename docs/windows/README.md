# Windows Support

The current branch provides a **basic Windows live pipeline**, not full macOS feature parity.

Run `cargo run --locked` from the repository root to open the live controls. Choose the primary desktop or moving test bars; select system audio, microphone or silence; enter an RTMP server/key and/or a new `.flv` recording filename; then press **Start**. Press **Stop and finish recording** before checking the file. No output begins automatically.

- [Functional testing and remaining work](WINDOWS_FUNCTIONAL_TESTS.md)
- [Implementation plan](windows_plan.md)
- [Original infrastructure milestone](WINDOWS.md)
- [GPU preview ownership](WINDOWS_GPU.md)
- [Frame scheduling](WINDOWS_CAPTURE.md)
- [Preview benchmark](WINDOWS_BENCHMARK.md)
- [Metric semantics](WINDOWS_METRICS.md)
- [Historical phase-four acceptance](WINDOWS_ACCEPTANCE.md)
- [Historical preview measurements](benchmarks/README.md)

The live path uses DXGI desktop duplication with CPU readback/conversion and the Microsoft software H.264/AAC encoders. It does not yet use the diagnostic GPU frame pool for capture-to-encoder transport. Its performance must not be inferred from the earlier GPU-only preview benchmark. FFmpeg is used only as an external verification tool; the application does not invoke or require it.
