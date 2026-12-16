# Windows Support

The current branch provides a **basic Windows live pipeline**, not full macOS feature parity.

Run `cargo run --locked` from the repository root to open the live controls. Choose a monitor (including rotated displays) or moving test bars, and select audio Input and Output devices independently (or Off). Auto setup runs on opening and recommends resolution, FPS and bitrate for the remembered monitor; all three values remain editable above **Start**.

The window follows the Mac distribution: top bar, a large live preview, quality controls, five bottom panels (Scenes, Sources, Mixer, Destinations and Controls), and status. The preview works before output starts and shares the recording session's captured frames while running. Scenes shows the current single capture pipeline; the full scene editor remains pending. The Mixer has live per-source gain, mute, stereo peaks and a clipping indication.

Enter an RTMP server/key and/or a new `.flv` recording filename. **Popular streams** fills server defaults from the Mac platform list, while **Get my Stream Key** opens the recognized platform's dashboard. The key remains manually entered and masked. Press **Start**, then **Stop and finish recording** before checking the file. No output begins automatically.

The Windows panel creates `%LOCALAPPDATA%\midulive\setting.json` and remembers Input, Output, monitor, FLV path, language and audio controls. A language menu reuses the Mac Spanish/English/system translations. Stream keys and RTMP URLs are not saved by this panel. High-resolution/software encoding performance requires testing on the intended workload. The common Mac config, scene history and clipboard implementations are now available on Windows, with private native file persistence, but the complete common editor is still pending.

- [Parity & optimization roadmap](WINDOWS_ROADMAP.md)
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
