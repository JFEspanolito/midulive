# Windows Frame Delivery Contract

The Phase 2 foundation provides identities, scheduling and clocks. It does not acquire desktop, window, camera or browser images.

`CaptureKey` uses a stable Windows display device path, a pointer-width window handle, a camera device identifier, a video path, or the full browser rendering identity (URL, dimensions, fps, adaptive pacing and CSS). Window handles identify a live native window; persisted configuration and handle reuse validation belong to the acquisition milestone.

`FrameSlot<T>` expects cheap cloned resource handles, such as `platform_windows::GpuFrame`. Publication stores the frame and its generation under one lock. `wait_newer` returns a consistent frame/generation pair, requires a strictly greater generation and rechecks after spurious wakeups against the original timeout. Generations saturate at `u64::MAX` rather than wrapping.

The PTS queue holds at most 12 frames without heap growth. Equal or backward PTS removes the future tail. Scheduling retains at most the latest expired frame; capacity exhaustion evicts the oldest queued frame. `present_through` publishes the latest due frame and never presents a future frame early. Replaced, expired, rolled-back and evicted resources are released outside both frame and scheduling locks. Standby camera pacing retains the Mac five-fps policy.

`video_ticks` calculates each boundary from a shared monotonic origin. `video_ticks_at` supplies an explicit origin for independent timelines and deterministic checks. Zero fps is normalized to one, indexes and nanosecond counts saturate instead of wrapping, and an unrepresentable host-clock boundary falls back to the supplied observation time. This exceptional fallback is not a usable presentation deadline. No Apple framework or pixel-buffer alias is exposed.

Deterministic unit coverage checks publication snapshots, PTS boundaries, rollback, capacity, lock-free resource release, standby pacing, identity separation and the 60-fps grid after twelve hours:

```powershell
cargo test --bin midulive windows_engine:: --locked --offline
```
