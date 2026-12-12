# Windows Functional Testing

## What Is Implemented

- Default `cargo run --locked`: a Windows live control panel, with no automatic broadcast.
- Primary-monitor DXGI desktop capture or a moving synthetic test pattern; aspect-preserving scaling to the requested even resolution.
- Microsoft Media Foundation H.264 software encoding, 4 Mbps, baseline profile, no B frames, two-second GOP. Default 1280x720 at 30 FPS; CLI permits 15/30/60 FPS and even sizes from 320x180 through 1920x1080.
- WASAPI system audio **or** the default microphone, converted to stereo 48 kHz; silence is also selectable. QPC placement fills silent gaps and trims late packets. AAC-LC at 128 kbps, including short-input lookahead draining.
- Shared FLV/AMF and RTMP/RTMPS protocol code, local FLV recording, and simultaneous RTMP plus recording. Existing files are never overwritten.
- Single-owner native session, bounded native audio polling, no unbounded output queue, explicit errors and stop/drain/flush. A slow socket stalls the session and reduces video cadence; automatic recovery is not implemented.
- Stream key is masked in the panel and is not persisted. CLI accepts it only through `MIDULIVE_STREAM_KEY`. Worker status redacts the configured key.
- Existing explicit GPU smoke/benchmark commands remain available.

Windows 10 2004+ or Windows 11, x86-64/MSVC, an unlocked interactive D3D11 desktop, and Windows Media Foundation codecs are required. Windows N/KN may require the Media Feature Pack. Other systems are not certified by the local checks.

## Run the Application

```powershell
cargo run --locked
```

1. Keep private information off the primary monitor; that entire monitor is the captured source. There is no capture preview in this initial control panel.
2. For a safe first check, leave the RTMP fields empty, enter an absolute **new** `.flv` path in an existing writable directory, and start recording. Stop before opening the file.
3. Select **System** audio and play known audio through the default output device. Repeat with **Microphone** while speaking. These are separate selectable modes, not a combined mixer.
4. To test a live service, enter its server URL and key separately. Prefer the service's private/test mode. Start, inspect its incoming-stream dashboard, then stop. No external broadcast was performed by the automated checks.
5. Leave the panel open until it reports Finished or a concrete error. Closing waits for pending native/socket calls and file flushing, which can take several seconds. Settings are session-only.

## Manual Acceptance Checklist

- [ ] The panel opens, inputs remain responsive, the key stays masked, and Start/Stop can be repeated using a different recording filename.
- [ ] The received/recorded picture matches the primary display, has correct colors/aspect ratio, and remains continuous when the desktop is static.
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

- Windows build and full Cargo workspace suite passed: **60 passed, 2 ignored**. The default suite skips two hardware-dependent probes; both were also run explicitly and passed on the current machine.
- Three-second real-desktop recordings with silence, system audio and microphone were identified as H.264 1280x720 plus AAC 48 kHz stereo and decoded without errors using installed ffprobe/ffmpeg. This proves valid media, not subjective audio/video quality.
- Five-second real-desktop/system-audio RTMP transmission to a **loopback-only** FFmpeg receiver plus simultaneous local recording passed: 150 encoded video frames, 235 AAC packets, client exit 0, receiver exit 0, received duration about 5.013 seconds, complete decode exit 0. The receiver logged an I/O warning when the RTMP publisher closed; media remained decodable. No external destination or real key was used.
- A separate ten-second headless desktop/system-audio recording produced 300 H.264 frames and 469 AAC packets. Process CPU time was 4.562 seconds over 10.432 seconds wall time (43.74% of one logical core). This single development-profile sample excludes the control panel and is not a sustained-load or parity claim. See [machine-readable local evidence](evidence/windows-live-local.json).
- The application has no FFmpeg runtime dependency. FFmpeg's test receiver uses the documented RTMP listen mode: [protocol documentation](https://www.ffmpeg.org/ffmpeg-protocols.html#rtmp).
- Independent verification found and reproduced two credential-disclosure routes (server warning text and whitespace normalization); both were corrected in one batch. Public CLI regressions failed before the fix and passed afterward; the independent targeted recheck confirmed no key in console or rotating logs.
- Independent decode probes passed at 320x180/15 FPS, 642x362/30 FPS and 1920x1080/60 FPS. The one-second 1080p60 software probe produced only 41 frames, so selecting a rate does not certify the hardware can sustain it.
- Visual inspection, listening, sustained live-service acceptance, other hardware/OS variants, release packaging, and Mac execution remain manual/pending. The current computer-use native pipe was unavailable in prior acceptance work.

## Still Unimplemented

Full scene editing/compositing and scene previews; multiple monitors/window/camera selection; cursor composition; rotated-monitor capture; GPU capture-to-encoder transport and hardware video encoding; simultaneous mic/system mixing and voice processing; MP4 recording; reconnect/keyframe recovery and packet fanout policies; media files, browser sources, background removal, chat/alerts; Twitch Enhanced/multiple qualities; shared OAuth/configuration/UI parity; installer, updater and Windows release/signing pipeline. These are remaining implementation work, not tests the user can complete by running a command.
