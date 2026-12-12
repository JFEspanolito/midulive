# Windows Phase 4 Acceptance

> Historical milestone evidence. For the current basic live pipeline and remaining work, see [functional testing](WINDOWS_FUNCTIONAL_TESTS.md). Default `cargo run` now opens live controls.

Assessed code baseline: `0d85866` on `addWindowsSupport`.
Result: **the implemented Windows infrastructure preview passes its available checks; complete Windows application acceptance is blocked by unfinished Phase 2 implementation.**

No application source was changed for this acceptance. Twenty Windows source files remain empty. Passing preview tests does not establish capture, recording, streaming or installer functionality.

## Acceptance Matrix

| Phase 4 milestone | Result | Evidence or blocker |
| --- | --- | --- |
| 1. Platform-independent logic and target-specific build configuration | PASS for the current Windows scope | `cargo test --workspace --locked --offline`: 28 passed. `cargo build --locked --offline`: exit 0. Includes the Mac-target linker/OAuth fixtures, not native Mac execution. |
| 2. Genuine Windows window and GPU preview | Automated checks PASS; visual inspection UNAVAILABLE | Native hardware tests and `--windows-preview-smoke` passed with the NVIDIA GeForce GTX 1080. The smoke presented three frames. Computer-use inspection failed because the native pipe is unavailable; no screenshot claim is made. |
| 3. Screen/window acquisition and composition | BLOCKED | `engine/devices.rs` and `engine/compositor.rs` are empty. The preview produces GPU test frames rather than desktop/window captures. |
| 4. Video encoding and audio integration | BLOCKED | `engine/video_encoder.rs` and `engine/audio.rs` are empty. No codec, microphone, loopback or A/V synchronization acceptance is possible. |
| 5. Finalized, playable recording | BLOCKED | `engine/recorder.rs` and `engine/recorder/index.rs` are empty; there is no Windows recording pipeline to produce a validation file. |
| 6. Local RTMP streaming, reconnect and recovery | BLOCKED | `engine/rtmp.rs`, `engine/flv.rs` and `engine/output.rs` are empty. No server or network transmission was started to simulate this milestone. |
| 7. Remaining sources, effects, dual canvases, chat/alerts and Enhanced Broadcasting | BLOCKED | Source modules, compositor submodules, `engine/core.rs`, `engine/enhanced.rs` and enhanced-session orchestration remain empty. |
| 8. Windows packaging, verification and update replacement | BLOCKED / separate delivery | `update.rs` is empty. The current debug executable is a development artifact; an installer, signature policy and update mechanism have not been implemented or published. |

## Executed Checks

- Workspace tests: **28 passed**, zero failed; exit 0.
- Windows development build: exit 0. Existing warnings concern future acquisition/settings APIs that are not yet connected; they were not suppressed.
- `--help`: exit 0 and documents the explicit preview benchmark.
- `--windows-preview-smoke`: exit 0 after three hardware frames.
- `--selftest`: exit 1 with explicit unsupported-command rejection. This is a successful rejection check, **not** a successful Windows engine self-test.
- `--windows-preview-benchmark --seconds 0`: exit 1 with empty stdout and an explicit invalid-argument diagnostic.
- One-second 1280x720 and 1920x1080 benchmark measurements: exit 0, 61 successful presentations each, zero new source-texture allocations and zero pool exhaustion during measurement. Both include a separate warm-up period.
- Approximate reported rates were 60.96 and 60.97 FPS. These short-window figures include the first boundary frame; they do not demonstrate a frame cadence above the 60-fps target.

The initial test worker was interrupted by the server restart after 25 completed tests and before a final native-test result. Recovery checked Git state, the incomplete log and the absence of running Cargo/test processes. The full cached test command was then repeated once to obtain the complete result above; no interrupted run was presented as successful.

Machine-readable current evidence, probe outcomes and the exact empty-file inventory are in [windows-phase4-evidence.json](../acceptance/windows-phase4-evidence.json).

## Unavailable or Skipped Proof

- Native Mac build/runtime: not executed on this Windows host; pending with the Mac tester. Target-configuration fixtures cannot replace it.
- Manual/screenshot inspection: unavailable because the computer-use native pipe is missing. Automated GPU resource/readback/presentation checks passed.
- Release-profile measurements and packaging: not executed. A release build would not supply the twenty missing implementation files or certify an installer.
- GPU execution time/utilization and full-pipeline A/V behavior: unavailable; benchmark output preserves unknown values rather than fabricated zeroes.
- Playable recording, local RTMP recovery, complete source/effect scenarios, dual-canvas streaming and signed updates: not executed because their implementations are absent.

## Required Continuation

Return to Phase 2 rows 2-9 before attempting full acceptance again. The next planned implementation block is reusable FLV/RTMP/voice/recording-index logic, followed by native device acquisition, audio/video encoding, composition and integration. After those behaviors exist, run the corresponding Phase 4 scenarios with real recordings and a local RTMP endpoint.

This report accepts only the current preview boundary. It grants no full-application, packaging, release or publishing approval. No push, PR, installer publication or remote streaming was performed.
