# Windows Support

The current branch provides a **basic Windows live pipeline**, not full macOS feature parity.

Run `cargo run --locked` from the repository root to open the live controls. Choose a monitor (including rotated displays) or moving test bars, and select audio Input and Output devices independently (or Off). Auto setup runs on opening and recommends resolution, FPS and bitrate for the remembered monitor; all three values remain editable above **Start**.

Enter an RTMP server/key and/or a new `.flv` recording filename. **Popular streams** fills server defaults from the Mac platform list, while **Get my Stream Key** opens the recognized platform's dashboard. The key remains manually entered and masked. Press **Start**, then **Stop and finish recording** before checking the file. No output begins automatically.

The Windows panel creates `%LOCALAPPDATA%\midulive\setting.json` and remembers Input, Output, monitor, FLV path and language. A language menu reuses the Mac Spanish/English/system translations. Stream keys and RTMP URLs are not saved. High-resolution/software encoding performance requires testing on the intended workload. These changes leave the Mac UI and backend unchanged; the Windows panel reuses shared Spanish/English localization, while the complete common editor is still pending.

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
