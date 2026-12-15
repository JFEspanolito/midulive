# Windows Infrastructure Preview

> Historical milestone evidence. For the current basic live pipeline and remaining work, see [functional testing](WINDOWS_FUNCTIONAL_TESTS.md). Default `cargo run` now opens live controls.

Phase 1 provides a GPUI window with a hardware Direct3D 11 child preview. It is not yet the Windows streaming application: capture, encoding, configuration editing, recording, web sources and streaming remain Phase 2 work.

## Build and Run

Initial compatibility baseline: Windows 10 version 2004 or later and Windows 11, x86-64, with a Direct3D 11 feature-level 11.0 hardware adapter. Only the local Windows 10 22H2 x86-64 machine has been exercised so far; other versions and architectures are not certified by these checks.

Use the MSVC Rust toolchain and Visual Studio C++ build tools:

```sh
cargo build --locked
cargo run --locked
cargo run --locked -- --windows-preview-smoke
cargo run --locked -- --windows-preview-benchmark --seconds 5 --size 1280x720
cargo test --workspace --locked
```

The smoke command creates the GPUI window and native preview, presents at least three hardware frames, then exits. Hardware/startup/presentation errors or early closure return a nonzero exit status. `--help` lists the supported Windows arguments. Mac commands such as `--selftest` and `--import-obs` fail explicitly on this preview build.

The preview alternates blue and green test frames. It does not capture the desktop or use camera/microphone permissions. Logs use `%LOCALAPPDATA%\Midulive\Logs`, or the existing `MIDULIVE_LOG_DIR` override.

## Platform Boundaries

- Root Cargo dependencies select Apple frameworks and `crates/platform` only for macOS. Windows selects `crates/platform-windows`.
- Native workspace crates are empty on other operating systems, so Windows workspace tests do not compile Apple APIs.
- `build.rs` uses Cargo's compilation target to emit the existing Mach-O/Info.plist link actions only for macOS. OAuth environment precedence remains unchanged.
- Windows builds embed the project icon from `web/favicon.ico` as resource 1 through `resources/midulive.rc`. The Windows SDK resource compiler must be installed. `cargo test --test build_target` checks the icon group and images in the linked executable.
- `src/main.rs` preserves the Mac startup path and dispatches Windows to `src/backend_windows/bootstrap.rs`.
- Shared locale selection uses ordered Windows UI languages through the safe native crate. Shared logging retains its existing queue, rotation and panic behavior; native QoS is Mac-only and the Windows log directory is platform-specific.
- The application retains `#![forbid(unsafe_code)]`. Native Windows calls live in a separate crate with explicit safety comments and UI-thread-bound ownership.

## GPU Ownership and Preview Scope

The current GPUI snapshot accepts Apple pixel buffers in its public surface API; it has no public D3D11 texture import path. This preview therefore hosts a native child HWND inside the GPUI window. It does not modify the vendored renderer or upload CPU images to simulate native interoperability.

The native preview owns one D3D11 hardware device/context and a two-buffer flip-model swap chain. A bounded three-texture BGRA pool produces immutable GPU frame leases. Textures are cleared on the GPU and copied GPU-to-GPU into the presentation buffer. Resources are recreated on size changes, not per frame; retained frames keep retired textures alive until their consumers release them. The context owner cannot move between threads. GPU resources owned by the preview are released before destroying the child window.

The preview uses GPUI frame scheduling and synchronized presentation. Its parent bounds are converted to physical pixels for DPI-aware resizing. Minimized/zero-sized content performs no rendering work. No software rasterizer fallback is presented as hardware acceleration.

This proves texture ownership, native presentation, resizing and teardown for the diagnostic path. It does **not** prove texture import into GPUI's scene, cross-device sharing, capture-to-encoder interoperability, overlay composition or complete application performance. Those decisions must be measured before the full capture/compositor/encoder implementation.

## Remaining Common-Code Coupling

The minimal Windows bootstrap enables only the shared language and logging modules. The following modules remain Mac-gated rather than being replaced by incomplete Windows implementations:

| Module | Remaining native work |
| --- | --- |
| `src/common/config.rs` | Credential-file permissions, atomic replacement and existing write ordering need a Windows persistence implementation. |
| `src/common/obs_import.rs` | Native media dimensions and display enumeration depend on the working Windows engine. |
| `src/common/twitch/chat.rs` | Unix wakeup sockets need a Windows-compatible cancellation mechanism. |
| `src/common/ui/**` | Native input, display/accessibility integration, detached workers and preview/engine types require their Windows counterparts. |

These gates isolate the unfinished features from Windows startup. They do not make all of `common` portable. The frame-foundation modules and facade are now implemented; 20 original Windows placeholder files remain empty.

## Phase 2 Frame Foundations

The preview now renders immutable native frames, publishes them through `FrameSlot<GpuFrame>`, and presents only newer generations. The production path uses an origin-based 60-fps tick grid and never waits for a pool slot or a new frame. Actual presentation status controls the smoke frame count; an occluded frame is not counted as presented.

The native pool contains three textures at the current size. Retaining a clone prevents reuse; exhaustion returns `None` without growth. Resize creates a new pool while retained old frames keep their pixels and dimensions. This is a per-size pool bound, not a global limit on memory retained by consumers across repeated resizes.

Windows capture keys, bounded PTS scheduling, standby pacing and drift-free monotonic clocks are implemented without Apple types. This milestone does not yet acquire devices or pixels. GPU format/adapter capabilities are queried; unimplemented codec support, utilization, temperature and power telemetry remain explicitly unknown.

See [GPU ownership](WINDOWS_GPU.md) and [frame delivery](WINDOWS_CAPTURE.md) for the complete lifetime and timing contracts. Windows workspace verification passes 20 tests, including ten scheduling/clock tests and two native hardware tests. Build and integrated three-frame smoke pass. The old and new executables produce identical exit codes, stdout and stderr for `--help`, `--selftest`, an unknown option and `--windows-preview-smoke`.

## Observed Checks

Phase 3 adds an explicit, bounded GPU-preview benchmark with warm-up and a JSON report. It measures presentation cadence, submit wall time, process CPU/RAM, optional process-local GPU memory and pool allocation/exhaustion deltas. Unknown GPU execution/utilization and A/V metrics remain unavailable. See [benchmark usage](WINDOWS_BENCHMARK.md), [native metric semantics](WINDOWS_METRICS.md), and [actual local samples](benchmarks/README.md). The controlled 720p/1080p development-profile samples reached approximately 60 FPS with zero new source-texture allocations during measurement. This does not complete Phase 2 capture/codec/streaming work.

- Windows `cargo check --locked --offline` and `cargo build --locked --offline` passed.
- Nine tests passed with `cargo test --workspace --locked --offline`: shared language semantics, target-specific linker actions, OAuth precedence, CLI help/rejection, and hardware frame resize/readback/child-window cleanup.
- The native GPU test checks the actual rendered BGRA pixel using a staging readback only in test code. RGB tolerates one least-significant byte of hardware UNORM rounding; alpha is checked exactly. Production preview performs no CPU frame readback.
- `--windows-preview-smoke` passed on Windows 10 Pro 10.0.19045 x86-64 with an NVIDIA GeForce GTX 1080, presenting three frames and exiting with code 0.
- Automated screenshot inspection could not run because the computer-use native pipe was unavailable. Manual visual inspection remains pending.
- Native Mac build/runtime verification remains pending with a Mac tester. Windows checks do not certify the Mac runtime.

The first dependency download needed a command-scoped Cargo `http.check-revoke=false` workaround for the local Schannel revocation-check failure. TLS certificate/hostname validation remained enabled; no global Cargo or system configuration was changed. Subsequent checks used the locked offline cache.
