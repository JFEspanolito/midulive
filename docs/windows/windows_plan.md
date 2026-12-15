# Windows Support Plan

Branch: `addWindowsSupport`.
Goal: add Windows support while preserving existing macOS behavior, features, and performance characteristics.
Active implementation: the connected basic Windows live pipeline is tracked in `odd/task/windows/windows-functional-pipeline.md`. See `docs/windows/WINDOWS_FUNCTIONAL_TESTS.md` for actual capabilities, local proof and remaining feature work. Phase 2 rows 2, 3, 5 and 8 are partially implemented; full parity is not complete.

## Current State

Windows currently opens a separate basic live panel, not the complete Mac application. It supports selection of landscape and rotated monitors, software H.264/AAC, selectable WASAPI input/output devices with mixing, RTMP and FLV recording. The panel has quality controls, monitor-based Auto setup, server presets and local device/path preferences. See the functional testing document for current verification and limits.

### Mac feature parity still pending

| Area | Existing Mac behavior still missing from Windows |
| --- | --- |
| UI and language | Windows uses the shared Mac theme, localization, top bar, flexible preview, five responsive dock sections and status strip. A Windows-specific view provides native output controls. The full shared MainView, account panels and advanced dialogs remain Mac-only. |
| Scenes and preview | Windows has session-local scene editing with one feed per scene and a black output for hidden or empty scenes. Scene persistence, live switching, multi-layer composition, crop/transform, transitions and multiple canvases remain pending. |
| Sources | Desktop, test pattern and blank output are connected. Window and camera capture, cursor composition, images, text, colors and counters still need editor integration. |
| Encoding and recording | Hardware video encoding, GPU capture-to-encoder transport, HEVC, MP4 recording and recording indices. Windows currently uses software H.264 and FLV. |
| Audio | Voice processing. Device selection, gain/mute, real stereo meters and two-source mixing already work. |
| Streaming | Multiple destinations, reconnect/resynchronization, output backlog policies and Twitch Enhanced Broadcasting/multiple qualities. Windows currently has one synchronous destination. |
| Integrations and effects | Twitch/YouTube account login, chat, alerts, browser/media sources and background segmentation. Preset links do not implement these integrations. |
| Configuration and delivery | Full profiles, scene/destination settings, OBS import, updater, installer and signed Windows release delivery. Windows setting.json stores device/path preferences and language; it is not the complete Mac project/profile model. |

Empty filenames are not sufficient evidence of a missing feature: Windows FLV and RTMP use the shared implementations through explicit paths in `engine/mod.rs`. Native Mac build/runtime validation remains separate and pending.

### Historical infrastructure snapshot

The following bullets describe the original preview milestone and must not be read as the current live-pipeline state.


- Application sources are organized under `src/common` and `src/backend_mac`.
- The existing macOS native crate remains in `crates/platform`.
- `src/backend_windows` contains the Windows bootstrap and the first frame-foundation modules (`sys`, `capture`, `gpu` and their facade); 20 planned engine/source files remain empty.
- The application selects the existing Mac engine on macOS and the GPUI/native D3D11 preview on Windows. The preview now exercises the bounded native GPU pool and generic latest-frame slot; acquisition and streaming are not connected.
- Cargo dependencies and linker actions are target-specific. Shared language and logging run on Windows; remaining Apple/Unix-dependent common modules stay Mac-gated pending their engine/feature milestones.
- Native macOS compilation and runtime validation remain pending with a Mac tester.
- Phase 1 resolved the local dependency-download blocker with a command-scoped workaround. Subsequent Windows builds and tests use the locked offline cache; no global TLS/Cargo settings were changed.

## Implementation Rules

- Preserve existing configuration, observable behavior, module contracts, timestamps, and lifecycle semantics unless a change is explicitly agreed upon.
- Reuse platform-independent Rust logic. Extract shared code in bounded changes instead of maintaining divergent copies.
- Adapt native operations to Windows APIs rather than reproducing Apple-specific types or assumptions.
- Keep the application's `#![forbid(unsafe_code)]` boundary. Encapsulate Windows FFI requiring unsafe code behind a narrow, safe native interface.
- Keep Mac implementations intact when introducing platform-specific seams.
- Work incrementally. Individual files may be implemented separately, but completion is demonstrated by a working connected milestone.
- Keep commits scoped to coherent behavior and its verification when committing is authorized. Do not publish or push without authorization.
- Do not claim performance parity or successful platform support from source inspection alone.

## Phase 1: Prepare the Infrastructure

Status: implemented for the Windows infrastructure preview, with independent Windows verification passed. Manual visual inspection and native Mac validation remain pending. See `docs/windows/WINDOWS.md` and `odd/task/windows/windows-phase-1.md` for observed results and remaining boundaries.

1. Define the supported Windows versions and architectures before finalizing API requirements. Detect GPU and codec capabilities rather than assuming their availability.
2. Separate native dependencies by compilation target in Cargo while preserving the Mac dependency graph.
3. Condition platform-specific linker behavior in `build.rs`. Preserve the existing environment and OAuth credential handling.
4. Establish the Windows native interface and its ownership rules while keeping unsafe code out of the application crate.
5. Identify and isolate Apple/Unix coupling in `common`: locale, logging/thread policy, OBS import, filesystem permissions, Twitch sockets, and native UI/display operations. Preserve the existing Mac branches and behavior.
6. Verify the resolved GPUI stack with a genuine Windows window and GPU-backed frame preview. Existing Windows bindings in the vendored dependency do not establish that this application's preview path works.
7. Prove resource interoperability before committing to the full capture and encoder design. Investigate Windows Graphics Capture, Direct3D 11, and Media Foundation as the initial native video path.
8. Add target-specific startup/module wiring incrementally. Do not make incomplete Windows modules appear to provide working features.

Implementation boundary: the current GPUI surface API is Apple-only. Phase 1 uses a hardware D3D11 child HWND hosted by GPUI, with GPU texture-to-swap-chain presentation. This does not yet establish GPUI scene texture import or capture/encoder resource interoperability. Common modules that require the unfinished engine stay Mac-gated; their remaining native work is listed in `docs/windows/WINDOWS.md`.

### Phase 1 Acceptance

- Windows dependency resolution and build steps do not invoke Apple frameworks or Mach-O-specific linker actions.
- A minimal Windows window can display a real GPU-backed frame using the selected integration path.
- Native resource ownership, thread requirements, and shutdown behavior are understood and exercised.
- macOS dependencies, startup, and existing behavior remain covered by their applicable checks; native Mac proof is recorded separately from Windows or structural checks.
- Any unresolved common-code coupling, platform requirement, or environmental blocker is recorded before advancing.

## Phase 2: Implement the Windows Backend

Status: row 1 is implemented; Windows-functional checks and independent risk verification passed. Evidence is tracked in `odd/task/windows/windows-phase-2-foundations.md`. Rows 2-9 remain pending. This is an incremental foundation delivery, not complete Windows streaming support.

All paths in the table are relative to `src/backend_windows/`. The order describes dependency milestones, not a requirement to finish an entire file before connecting anything else.

| Order | Files | Responsibility and acceptance focus |
| --- | --- | --- |
| 1 | `engine/sys.rs`, `engine/capture.rs`, `engine/gpu.rs` | Capabilities, clocks, frame ownership, reusable buffers, capture identity, latest-frame publication, and GPU interfaces. Establish the resource contract used by capture, composition, encoding, and preview. |
| 2 | `engine/flv.rs`, `engine/rtmp.rs`, `engine/voice.rs`, `engine/recorder/index.rs` | Reuse packet serialization, protocol behavior, voice processing, and recording index logic. Respect existing dependencies and validate shared-code extractions independently. |
| 3 | `engine/devices.rs`, `engine/audio.rs`, `engine/video_encoder.rs` | Screen/window/camera acquisition, microphone and system audio, mixing, audio encoding, and hardware video encoding. Preserve timestamps, keyframes, device recovery, and session teardown. |
| 4 | `engine/compositor.rs`, `engine/compositor/chat_feed.rs`, `engine/compositor/twitch_alerts.rs` | GPU composition, scaling, color conversion, preview, text, chat, alerts, transforms, opacity, and rendering caches. Preserve current visual behavior. |
| 5 | `engine/output.rs`, `engine/recorder.rs` | Packet fanout, reconnect/resynchronization, header/keyframe recovery, MP4/FLV recording, and clean finalization. Preserve current backlog policies. |
| 6 | `engine/media.rs`, `engine/browser.rs`, `engine/segment.rs` | Video playback/looping, browser-source rendering and lifecycle, and background segmentation. Publish frames through the established ownership contract. |
| 7 | `engine/enhanced.rs`, `engine/core/enhanced_session.rs` | Twitch Enhanced negotiation, multiple qualities, interleaving, synchronized keyframes, and session orchestration. Requires working encoders, outputs, and clocks. |
| 8 | `engine/core.rs`, `engine/mod.rs` | Complete engine integration: scenes, shared capture, two canvases, render pacing, recording/streaming, statistics, and stop/restart behavior. Wire the facade incrementally during earlier milestones. |
| 9 | `selftest.rs`, `update.rs` | Extend self-test coverage throughout implementation. Complete full pipeline scenarios and implement updates only after Windows packaging, signature verification, and replacement policy are defined. |

### Native API Investigation

- Video: Windows Graphics Capture for acquisition, Direct3D 11 resources for the GPU path, and Media Foundation for the initial hardware encoding investigation.
- Audio: investigate WASAPI capture and loopback for microphone/system audio integration with the existing mixer and clock.
- Browser sources: prove browser rendering, transparency, lifecycle, and GPU interoperability early. Evaluate WebView2 without assuming that a composited control automatically provides the required offscreen frame path.
- Segmentation: prove a viable implementation and its resource cost early. Apple Vision is not a mechanical Windows API substitution.
- Updates: retain appropriate reusable version/release logic, but define Windows-specific package verification and executable replacement. Apple bundle/signature handling cannot be reused as Windows installation logic.

Browser and segmentation feasibility should be investigated before their final implementation milestone to expose architectural constraints early. Specific library versions and APIs must be checked when each implementation begins.

## Phase 3: Preserve and Measure Performance

Status: implemented and independently verified for the existing Windows GPU preview. Native snapshots, bounded benchmark accumulation, explicit scheduling context and real 720p/1080p samples are documented in `docs/windows/WINDOWS_BENCHMARK.md` and `docs/windows/benchmarks/README.md`. Verification evidence is tracked in `odd/task/windows/windows-phase-3-performance.md`. GPU execution/utilization, A/V drift and full streaming workloads remain unavailable until their implementations exist; Phase 2 rows 2-9 are not marked complete.

These criteria apply throughout implementation, not only after feature completion.

- Keep video frames GPU-resident where practical. Avoid GPU-to-CPU readback as the default interchange and measure any required copies rather than promising zero copies.
- Reuse textures, frame pools, and buffers. Keep resources alive until GPU consumers have finished.
- Share captures and encoded packet buffers between consumers. Encode per required canvas/quality rather than per destination.
- Preserve frame pacing, latest-frame behavior, and nonblocking preview notifications. Avoid busy loops or unneeded redraws.
- Preserve timestamp ordering, audio/video synchronization, and aligned keyframes across qualities.
- Preserve existing overload and recovery rules. Output channels currently use unbounded channels with explicit video/audio backlog policies; replacing them with a generic bounded queue would change behavior.
- Exercise cancellation, device disconnects, scene changes, and repeated start/stop under load. Verify resource and worker cleanup.
- Measure frame-time distribution, dropped frames, CPU/GPU usage, memory, and audio/video drift using fixed scenes, resolutions, and frame rates.
- Compare platforms only with disclosed hardware and matching workloads. Do not infer equal performance across different hardware.

## Phase 4: Acceptance and Delivery

Status: executed for the available Windows preview, with 28 tests, development build, GPU smoke and 720p/1080p benchmark probes passing. Full acceptance is **blocked** by unfinished Phase 2 rows 2-9 (20 empty Windows files). Native Mac, visual and release/package proof remain pending or unavailable. See `docs/windows/WINDOWS_ACCEPTANCE.md` and `docs/acceptance/windows-phase4-evidence.json`. This phase is not marked fully complete.

Prove milestones in this order:

1. Platform-independent logic checks and target-specific build configuration.
2. Real Windows window with GPU frame preview.
3. Screen/window acquisition and composition.
4. Video encoding and audio integration.
5. A finalized, playable recording.
6. Streaming to a local RTMP endpoint, including reconnect/recovery.
7. Remaining source types, effects, dual canvases, chat/alerts, and Enhanced Broadcasting.
8. Windows packaging and update verification/replacement as a separate delivery concern.

For each coherent milestone:

- Run meaningful focused checks for the behavior being implemented and the applicable existing regression checks.
- Record performance measurements for affected hot paths.
- Obtain Mac validation for shared changes and distinguish it from source-only checks.
- Report failed, skipped, unavailable, and pending checks explicitly.
- Commit a reviewable change when authorized, keeping unrelated tooling and local work out of it.

## Reference Material

- [Windows screen capture](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture)
- [Windows Rust bindings: capture-frame surfaces](https://microsoft.github.io/windows-docs-rs/doc/windows/Graphics/Capture/struct.Direct3D11CaptureFrame.html)
- [Media Foundation hardware transforms](https://learn.microsoft.com/en-us/windows/win32/medfound/hardware-mfts)
- [WASAPI loopback recording](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording)
- [WebView2 hosting modes](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/windowed-vs-visual-hosting)

These references informed the initial plan. Recheck current documentation and hardware compatibility at implementation time.
