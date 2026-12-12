# Windows GPU frame ownership

`platform_windows::GpuPreview` remains bound to its creating UI thread. Its safe
API owns the D3D11 device, immediate context, child window and swap chain; native
mutable handles and deferred contexts never escape into application code.

`render_frame(width, height, color, pts_ns)` returns an immutable, cheap-clone
`GpuFrame` with `width()`, `height()` and `pts_ns()` accessors. Frames hold GPU
textures, not CPU pixel buffers. The current size has three reusable textures.
Rendering only reuses a texture when the pool is its sole owner. Retaining any
clone therefore preserves its pixels; an exhausted pool returns `Ok(None)`
without waiting or allocating another resource. Zero dimensions also return
`Ok(None)`; invalid dimensions or color components return an error.

A size change transactionally allocates a replacement three-texture pool. Old
leases retain retired textures until their last clone drops. The three-resource
bound applies to the current size; outstanding consumers may retain older pools.
There is no hard bound on retained generations while callers request new sizes.

`present_frame(x, y, &frame)` rejects foreign-device frames before copying. It
resizes presentation buffers to the frame dimensions and queues a GPU-to-GPU
copy followed by presentation. Its boolean is true only for `S_OK`; occlusion or
another successful non-presentation status returns false. Existing `draw` keeps
its `Result<()>` contract and delegates to rendering and presentation.

All GPU writes and copies use the same owner-thread immediate context. Command
ordering protects queued presentation copies before reuse. This establishes no
cross-context, capture or encoder synchronization contract. `GpuFrame` is
`Send + Sync` through the native resource wrappers without custom unsafe trait
implementations; sharing a lease exposes only immutable metadata and reference
count ownership, never permission to operate the context concurrently. Leases
remain valid after the preview drops, and can be released on another thread.

`adapter_info()` queries the adapter name, LUID, dedicated/shared memory,
D3D feature level and BGRA8 texture/render-target format support. The Windows
`GpuStats::from_adapter` reports those facts and leaves utilization, thermal,
power and hardware-encoding support unknown. D3D11 rendering does not prove
hardware codec availability.

Hardware tests cover retained clones, bounded exhaustion, resource reuse,
retired-size pixel retention, foreign-device rejection, cross-thread lease
release, input validation, adapter queries and legacy resize/window cleanup.
Only tests stage pixels back to CPU memory; production frames stay GPU-resident.
