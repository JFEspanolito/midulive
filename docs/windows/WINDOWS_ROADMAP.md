# Windows Parity & Optimization Roadmap

Branch: `addWindowsSupport`
Baseline: [Windows Support](README.md) · [Functional Testing](WINDOWS_FUNCTIONAL_TESTS.md) · [Original Plan](windows_plan.md)

This plan covers the remaining work to take the current basic Windows live pipeline from a CPU-readback/software-encoded prototype to full end-to-end GPU performance, feature parity with macOS, and signed distribution.

---

## 1. End-to-End GPU Performance

### Current Bottleneck
The live path currently captures via DXGI Desktop Duplication with CPU readback/conversion, uploads frames for GPUI preview, and encodes H.264 on the CPU via Microsoft Media Foundation's software MFT. Meanwhile, `crates/platform-windows/src/frames.rs` and `video.rs` already implement a bounded D3D11 `GpuFrame` pool and swap-chain preview infrastructure that are not yet wired into the capture-to-encoder pipeline.

### Implementation Milestones
1. **GPU-Resident Capture & Rotation (`crates/platform-windows`, `src/backend_windows/engine/capture.rs`)**
   - Keep DXGI Desktop Duplication / Windows.Graphics.Capture (`WGC`) surfaces on the D3D11 device without CPU staging readback in the hot path.
   - Perform 90°/180°/270° rotation and aspect-preserving scaling on the GPU (D3D11 Video Processor or compute/pixel shader) into pooled `NV12` / `BGRA` textures.
2. **D3D11 Compositor (`src/backend_windows/engine/compositor.rs`, `gpu.rs`)**
   - Composite multi-layer scenes (monitor, window, camera, overlays, opacity, crop/transform) directly on D3D11 render targets.
   - Feed the live preview directly from the composited GPU texture (via the native D3D11 child surface or zero-copy shared handle) instead of per-frame CPU image upload.
3. **Hardware Video Encoding (`src/backend_windows/engine/video_encoder.rs`)**
   - Enumerate and select Media Foundation **Hardware MFTs** (`MFT_ENUM_FLAG_HARDWARE`) for **NVIDIA NVENC**, **Intel Quick Sync (QSV)**, and **AMD AMF** (H.264 and HEVC), falling back to software H.264 only when no hardware encoder is available or selected.
   - Pass `IMFDXGIDeviceManager` and D3D11 texture-backed `IMFSample`s directly from the compositor/video processor into the hardware encoder (`NV12` input).
   - Keep the encoder-agnostic frame pacing, 2-second GOP, and bounded PTS/clock contracts intact.
4. **Verification & Benchmarks**
   - Extend `--windows-preview-benchmark` / live telemetry to measure end-to-end GPU utilization, encode latency, dropped frames, and sustained 1080p60 / 1440p60 frame pacing against the CPU baseline in [WINDOWS_FUNCTIONAL_TESTS.md](WINDOWS_FUNCTIONAL_TESTS.md).

---

## 2. Advanced Sources and Features

### Milestones
1. **Window & Camera Capture (`src/backend_windows/engine/devices.rs`)**
   - **Window capture**: use `Windows.Graphics.Capture` (`GraphicsCaptureItem` for `HWND`) with proper DPI scaling, minimize/close handling, and optional cursor capture.
   - **Camera capture**: enumerate and capture UVC/virtual cameras via Media Foundation (`IMFMediaSource` / `IMFSourceReader`) with hardware-accelerated decoding where available.
2. **Browser Sources (`src/backend_windows/engine/browser.rs`)**
   - Integrate **WebView2** offscreen/visual hosting with alpha transparency, custom CSS injection, lifecycle sleep/wake when inactive, and automatic process recovery.
3. **Background Segmentation (`src/backend_windows/engine/segment.rs`)**
   - Implement person/background matte generation on Windows (e.g., Windows ML / DirectML model execution on GPU) and share temporal mask smoothing logic with macOS.
4. **Chat, Alerts & Text Rendering (`src/backend_windows/engine/compositor/chat_feed.rs`, `twitch_alerts.rs`)**
   - Render text, countdowns, chat feeds, and alerts using **DirectWrite** + **Direct2D/D3D11** interop into GPU textures cached by the compositor.
5. **Voice Processing (`src/backend_windows/engine/voice.rs`)**
   - Wire the shared/native voice processing pipeline (noise suppression / filters) between WASAPI input capture and the QPC-aligned stereo mixer.
6. **MP4 Recording & Indices (`src/backend_windows/engine/recorder.rs`, `recorder/index.rs`)**
   - Add MP4 container output (via Media Foundation Sink Writer or shared muxer) alongside FLV, plus clean finalization and recording index support.
7. **Auto-Reconnect & Packet Fanout (`src/backend_windows/engine/output.rs`)**
   - Replace the single synchronous destination loop with decoupled output queues, explicit video/audio backlog drop policies, automatic RTMP/RTMPS reconnect, and keyframe-aligned recovery.
8. **Twitch Enhanced Broadcasting (`src/backend_windows/engine/enhanced.rs`, `core/enhanced_session.rs`)**
   - Support multi-rendition negotiation, GPU-scaled quality tracks (e.g., 1080p/720p/360p), synchronized keyframes, and interleaved output.

---

## 3. Complete Editor Parity and Distribution

### Milestones
1. **Full Scene & Source Editor Integration (`src/backend_windows/editor.rs`, `src/common/editing.rs`, `src/common/config.rs`)**
   - Replace the current single-feed live panel (`src/backend_windows/live.rs`) with full integration of the shared `config.rs` / `editing.rs` project model: multi-layer scenes, crop/transform handles, transitions, dual/vertical canvases, and persistent scene/destination profiles.
2. **Full OAuth & UI Parity (`src/common/oauth.rs`, `twitch/`, `youtube/`, `ui/`)**
   - Unblock and adapt the remaining Mac-gated `src/common/` modules for Windows:
     - `twitch/chat.rs`: replace Unix wakeup sockets with a Windows-compatible cancellation primitive.
     - `obs_import.rs`: connect Windows display enumeration and native media dimensions.
     - `ui/**`: connect native Windows input, display/accessibility, and account login panels (Twitch/YouTube OAuth) while keeping `common/config.rs` private ACL persistence.
3. **Installer, Code Signing & Auto-Updater (`scripts/`, `src/backend_windows/update.rs`)**
   - Package portable `.zip` + per-user Windows installer (e.g., Inno Setup / MSIX without requiring admin privileges) with `.sha256` checksums.
   - Define the Windows release/code-signing workflow and implement `update.rs` with signature verification and safe executable replacement.
4. **Native macOS Build & Runtime Verification**
   - Run full `cargo check`, `cargo test --workspace`, and live runtime smoke/acceptance tests on a real macOS host to verify that the `src/common/` + `src/backend_mac/` + `crates/platform` reorganization introduced zero regressions on macOS.
   - Add CI jobs for both `macos-latest` and `windows-latest` to guard target isolation continuously.
