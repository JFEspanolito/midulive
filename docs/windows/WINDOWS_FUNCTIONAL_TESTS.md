# Windows Functional Testing

## What Is Implemented

- Default `cargo run --locked`: a Windows live control panel, with no automatic broadcast.
- DXGI desktop capture from a monitor selected in Source, or a moving synthetic test pattern; aspect-preserving scaling to the requested even resolution. Source lists all attached monitors by Windows device name and resolution, marking the primary and rotated displays. Captured pixels are oriented for 90/180/270-degree rotation. The primary remains the default. If a selected display is lost, capture never silently switches to another monitor.
- Microsoft Media Foundation H.264 software encoding, baseline profile, no B frames, two-second GOP. The panel runs Auto setup on opening, using the remembered monitor or the primary monitor on first launch. In the video strip, independent resolution, FPS and bitrate menus share a row with Auto setup. The panel offers 720p/1080p/1440p/4K, 15/30/60 FPS and 2-50 Mbps presets; changes apply to the next session and controls are disabled while running. Recording and streaming share these settings. CLI permits 15/30/60 FPS and even sizes from 320x180 through 3840x2160, retaining its default 1280x720 at 30 FPS and 4 Mbps; these are also the panel fallback if automatic setup fails. Higher settings increase software encoding cost; selecting them does not guarantee sustained output FPS.
- Auto setup reads the selected monitor's physical dimensions and current refresh rate. It preserves native resolution up to the 3840x2160 canvas limit, proportionally fitting larger monitors and rounding to even dimensions. It selects 15/30/60 FPS up to a 60 FPS cap (59 Hz is treated as 60; unknown refresh uses 30). Bitrate is an estimate of 0.1 bits per pixel per frame, rounded up to the next available preset, capped at 50 Mbps. This is a monitor-based recommendation, not a hardware performance benchmark. All three values remain manually editable. Discovery errors leave existing settings unchanged.
- Independent Input and Output selectors list active Windows audio devices by their system names and mark the default endpoints. Input captures the chosen microphone/input; Output captures playback from the chosen render endpoint through WASAPI loopback (it does not reroute application playback). Each offers Off. The panel initially keeps Input off and selects the default Output, preserving system-audio-only recording. Both may be enabled together: QPC-aligned stereo 48 kHz audio is summed in a bounded two-second buffer, with a 50 ms grace window, silence for gaps, duplicate/late-packet trimming and peak clipping. AAC-LC remains at 128 kbps. Selectors are locked during a session; unavailable or wrong-direction endpoints fail explicitly without falling back to another device. Device lists are detected when the panel opens; reopen after connecting new hardware. CLI system/mic/silence modes retain their existing default-device behavior.
- Shared FLV/AMF and RTMP/RTMPS protocol code, local FLV recording, and simultaneous RTMP plus recording. Existing files are never overwritten.
- Single-owner native session, bounded native audio polling, no unbounded output queue, explicit errors and stop/drain/flush. A slow socket stalls the session and reduces video cadence; automatic recovery is not implemented.
- Stream key is masked in the panel and is not persisted. CLI accepts it only through `MIDULIVE_STREAM_KEY`. Worker status redacts the configured key.
- On opening the Windows panel, `%LOCALAPPDATA%\midulive\setting.json` is created if missing. It stores the selected input/output endpoint IDs (including Off), display device name, optional FLV path, language and defaulted audio controls. Legacy four-field files load with System language without changing their saved bytes until the next user save. Changes are saved automatically through a same-directory temporary file and restored before startup Auto setup, so quality follows the remembered monitor. Missing devices remain visibly unavailable rather than silently selecting another. Invalid JSON is preserved and automatic saving is disabled for that launch, with an error shown. RTMP URLs, stream keys and manual quality values are not stored. A restored recording path still requires a new filename if the previous file already exists.
- Existing explicit GPU smoke/benchmark commands remain available.
- The window uses the common Mac theme. At 1188 logical pixels or wider the five dock panels share all available width. Below that threshold the same panels use full-width tabs. Video toggles the quality strip. Preview only hides the dock. Stop remains in the status bar during output.
- Resize from 720×540 through 1188×768 and maximize. Check both languages, including long device names. Verify each tab, vertical scrolling, growing button widths, preview proportions, and the Popular streams and Get my Stream Key buttons beside their respective fields.
- Add, rename, duplicate and delete scenes. Choose a monitor or the test pattern, hide the source, switch scenes and return. Check that visibility and monitor selection follow the scene. Empty and hidden scenes output black. Scenes last until the editor closes. Source edits are locked during output.
- Use Choose file to select a new FLV filename. Start recording ignores a configured RTMP destination. Start streaming ignores a saved file path. Stream and record requires both. Use only a local test receiver for automated checks.
- Real desktop/test preview runs without a recording or network output. A single latest owned frame is retained. Starting output stops/joins standalone preview and switches to session-published frames, avoiding a second capture owner; stopping resumes standalone preview. Superseded GPUI images are explicitly evicted. This remains CPU-readback/image-upload presentation, not the final GPU-resident compositor.
- Audio gain (0-200%) and mute update during a session without resetting its clock, apply to queued PCM, and persist with validated neutral defaults. Stereo peaks report real post-gain samples; combined clipping is reported separately. CLI output fields and neutral audio behavior are preserved.

Windows 10 2004+ or Windows 11, x86-64/MSVC, an unlocked interactive D3D11 desktop, and Windows Media Foundation codecs are required. Windows N/KN may require the Media Feature Pack. Other systems are not certified by the local checks.

## Run the Application

```powershell
cargo run --locked
```

1. Select a monitor in Source and keep private information off it; that entire monitor is captured. The center region previews the selected capture before output starts. Optionally click Auto setup, then adjust resolution, FPS and bitrate before starting.
2. For a safe first check, leave the RTMP fields empty, enter an absolute **new** `.flv` path in an existing writable directory, and start recording. Stop before opening the file.
3. Choose an Output device and play known audio through that endpoint. Choose an Input while speaking; test each independently with the other Off, then both together. Verify the recorded sources match the selected devices. Both Off must produce silence. Listening and long-duration synchronization still require manual checks.
4. To test a live service, enter its server URL and key separately. The Popular streams menu to the right of the server field offers the same defaults as the Mac app: YouTube, Twitch, Kick, Instagram, TikTok, X, Facebook and Custom. Selecting a preset fills only the editable server field; the stream key is always entered manually and is never changed by the menu. TikTok and Custom clear the server field for a user-provided URL. The menu is disabled during a session. Get my Stream Key sits to the right of the key field, directly below Popular streams. It enables when the current server matches a nonempty preset (including manually typed URLs, ignoring surrounding whitespace and trailing slashes), and opens that platform's dashboard in the default browser. Empty or custom servers keep it disabled; no key is read or sent by the button. Prefer the service's private/test mode. Start, inspect its incoming-stream dashboard, then stop. No external broadcast was performed by the automated checks.
5. Leave the panel open until it reports Finished or a concrete error. Closing waits for pending native/socket calls and file flushing, which can take several seconds. Device selections and the FLV path are remembered; other settings remain session-only.

## Manual Acceptance Checklist

- [ ] The panel opens, inputs remain responsive, the key stays masked, and Start/Stop can be repeated using a different recording filename.
- [ ] The received/recorded picture matches the selected display, has correct colors/aspect ratio, and remains continuous when the desktop is static.
- [ ] System audio is audible without clipping or unexpected gaps. Silence followed by playback resumes correctly.
- [ ] Microphone is audible. Compare a visible clap with its sound and inspect A/V drift after at least 15 minutes. Listening and long-duration synchronization are not established by codec decode success.
- [ ] Simultaneous live transmission and recording produce playable A/V; stopping finishes the local file. Opening an existing recording name fails without changing its bytes.
- [ ] Check the real service's codec/bitrate/keyframe acceptance, actual latency and authentication. RTMPS certificate handling is shared with Mac, but an external TLS broadcast was not exercised here.
- [ ] Disconnect the network or reject the key: the panel must show an error, preserve the local recording, and allow a fresh Start after correction. There is no automatic reconnect.
- [ ] Test minimize/restore, resizing/DPI, closing during a session, unavailable microphone permissions, default-device changes, display disconnection, lock/unlock, sleep/resume and another GPU. Capture/device loss currently stops with an error; restart explicitly.
- [ ] Observe CPU, RAM, GPU and achieved output FPS under the intended desktop/game workload for at least 15 minutes. Software conversion/encoding has a different cost from the old GPU-only benchmark.
- [ ] On macOS, the tester builds/runs the branch and verifies the existing scene preview, mic/system mixing, recording and RTMP stream. The shared FLV source is byte-preserving. Mac RTMP behavior is preserved; Windows alone suppresses untrusted legacy-warning payloads, and local protocol/credential regressions exercise both success and rejection. Windows checks do not certify the Mac runtime.

## Bounded CLI Checks

```powershell
# Real desktop and system audio, no network. Use a new filename each run.
cargo run --locked -- --windows-live --record C:\Videos\desktop-test.flv --seconds 10

# Deterministic codec/container check without capture/audio devices.
cargo run --locked -- --windows-live --source test --audio silence --record C:\Videos\codec-test.flv --seconds 3

# Optional CLI broadcast. Use your service's URL and a bounded duration.
$env:MIDULIVE_STREAM_KEY = '<your-key>'
cargo run --locked -- --windows-live --rtmp rtmps://your-server/app --seconds 30
Remove-Item Env:MIDULIVE_STREAM_KEY

cargo test --workspace --locked
cargo run --locked -- --windows-preview-smoke
cargo run --locked -- --windows-preview-benchmark --seconds 5 --size 1280x720

# Explicit interactive-device probes (ignored in the default deterministic suite).
cargo test -p midulive-platform-windows --lib desktop::tests::captures_owned_primary_desktop_pixels -- --ignored
cargo test -p midulive-platform-windows --lib audio::tests::wasapi_default_endpoints_provide_timed_capture -- --ignored
```

The live CLI defaults to ten seconds; it prints a final JSON status and exits nonzero on failure. `--help` lists all flags. Test/benchmark switches never silently enable streaming.

## Observed Local Evidence

### Shared model, audio controls and Mac-style layout (2026-12-14)

- The reused config tests (29), scene editing helpers (10), private Windows file writer (2), audio/core/settings and legacy CLI probes passed. Independent inspection verified protected current-user/SYSTEM ACLs before credential writes, replacement failure preserving old bytes, Mac save sequencing, compatibility with old preference files and live-control lock scope. The shared model is available; full editor integration remains pending.
- The integrated layout/preview candidate passed **126 workspace tests, 5 ignored**, the all-target check and a development build. The explicit native desktop-preview probe passed. A separate independent verifier passed 19 focused frame/capture/session/color-byte/server tests, including the native preview probe.
- Automated GUI inspection was unavailable: the Computer Use native pipe could not be reached. No screenshot, on-screen color, exact layout or language-switch interaction acceptance is claimed. Inspect those manually. Native Mac and external-service acceptance remain pending.

### First Mac-parity delivery (2026-12-14)

- The live panel now uses the existing common i18n implementation, with System/Spanish/English selection and persisted language. Status text is rendered in the current language, and language changes preserve Input entities, field values and key masking. CLI/native diagnostics retain their previous language contracts.
- Native capture rotates owned BGRA pixels for 90/180/270 degrees, separates raw staging dimensions from displayed dimensions, and retains selected-device recovery. Pixel-layout tests cover padded rows, corners, owned data and rejected bounds. The explicit hardware probe captured DISPLAY1 2560x1440, DISPLAY2 1080x1920 and DISPLAY3 2560x1440. This supersedes the earlier portrait-capture restriction; subjective orientation still needs visual acceptance.
- Full workspace suite after integration: **77 passed, 4 ignored**. All-target workspace compilation passed after final UI integration. No native Mac execution or GUI language/layout inspection was performed.
- The implementation work stopped before final delegated handoffs because of a usage limit. Parent integration and functional checks passed, but independent verification of the additive persisted-language field is unavailable. That proof remains pending; no independent PASS or complete Mac parity is claimed.

### Live control enhancements (2026-12-14)

- Follow-up regression: selecting a different video bitrate configured the encoder correctly but still advertised 4000 kbps in FLV/RTMP metadata. Metadata now derives from the selected bitrate. A real one-second FLV recording test reproduced 4000 instead of 12000 kbps before the fix and checks the AMF value in the resulting file.
- After that correction, the full `cargo test --workspace --locked --offline` suite passed: **69 passed, 4 ignored**. The earlier executable-lock blocker no longer reproduced during this run. This supersedes the blocked integration-rerun status below; native Mac and external-service/manual acceptance remain pending.

- `cargo check --workspace --all-targets --locked --offline` passed with no compiler errors. Existing dead-code warnings remain. Earlier `LiveSettings` undefined-type diagnostics came from the temporary test-only implementation and do not reproduce with the completed module.
- Latest `cargo test --workspace --locked --offline --lib --bins`: **58 passed, 4 ignored**. This includes device-mode silent recording, bounded timestamp mixing, server recognition, quality validation, settings creation/restoration and preservation of invalid JSON.
- The explicit attached-monitor probe detected three outputs: two landscape 2560x1440 displays and one rotated 1080x1920 display. Capture succeeded on both supported landscape monitors; portrait capture remains unsupported.
- The explicit audio endpoint probe enumerated the Corsair microphone and Realtek/Corsair playback outputs, opened each selected endpoint, and rejected incorrect endpoint directions and missing IDs. Independent audio verification also passed simultaneous opening/polling and scratch mixer probes. These checks do not establish audible source identity or long-duration A/V synchronization.
- Full workspace/integration tests passed after the audio changes. A later full rerun was blocked because the open application locked `target/debug/midulive.exe`; the final unit suite and all-target check above avoid replacing that running executable. GUI placement, settings restoration across an actual application restart, external RTMP/RTMPS service acceptance, and native Mac execution remain pending manual checks.
- The user reported successful desktop/audio recording. No external stream key, authenticated dashboard session or live-service broadcast was used in automated verification. Windows source and dependency gates isolate these changes from the Mac build; this is structural evidence, not a native Mac build result.

### Original pipeline milestone

- Windows build and full Cargo workspace suite passed: **60 passed, 2 ignored**. The default suite skips two hardware-dependent probes; both were also run explicitly and passed on the current machine.
- Three-second real-desktop recordings with silence, system audio and microphone were identified as H.264 1280x720 plus AAC 48 kHz stereo and decoded without errors using installed ffprobe/ffmpeg. This proves valid media, not subjective audio/video quality.
- Five-second real-desktop/system-audio RTMP transmission to a **loopback-only** FFmpeg receiver plus simultaneous local recording passed: 150 encoded video frames, 235 AAC packets, client exit 0, receiver exit 0, received duration about 5.013 seconds, complete decode exit 0. The receiver logged an I/O warning when the RTMP publisher closed; media remained decodable. No external destination or real key was used.
- A separate ten-second headless desktop/system-audio recording produced 300 H.264 frames and 469 AAC packets. Process CPU time was 4.562 seconds over 10.432 seconds wall time (43.74% of one logical core). This single development-profile sample excludes the control panel and is not a sustained-load or parity claim. See [machine-readable local evidence](evidence/windows-live-local.json).
- The application has no FFmpeg runtime dependency. FFmpeg's test receiver uses the documented RTMP listen mode: [protocol documentation](https://www.ffmpeg.org/ffmpeg-protocols.html#rtmp).
- Independent verification found and reproduced two credential-disclosure routes (server warning text and whitespace normalization); both were corrected in one batch. Public CLI regressions failed before the fix and passed afterward; the independent targeted recheck confirmed no key in console or rotating logs.
- Independent decode probes passed at 320x180/15 FPS, 642x362/30 FPS and 1920x1080/60 FPS. The one-second 1080p60 software probe produced only 41 frames, so selecting a rate does not certify the hardware can sustain it.
- Visual inspection, listening, sustained live-service acceptance, other hardware/OS variants, release packaging, and Mac execution remain manual/pending. The current computer-use native pipe was unavailable in prior acceptance work.

## Still Unimplemented

Full scene editing/compositing and scene previews; window/camera selection and simultaneous multi-monitor composition; cursor composition; GPU capture-to-encoder transport and hardware video encoding; voice processing; MP4 recording; reconnect/keyframe recovery and packet fanout policies; media files, browser sources, background removal, chat/alerts; Twitch Enhanced/multiple qualities; shared OAuth/configuration/UI parity; installer, updater and Windows release/signing pipeline. These are remaining implementation work, not tests the user can complete by running a command.
