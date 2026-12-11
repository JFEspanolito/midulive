# Windows preview measurements

`GpuPreview::performance_snapshot()` collects optional read-only measurements
on demand. No sampling thread, additional process access or permissions are
required. Each failed OS/driver query produces `None` for the corresponding
measurement rather than a fabricated zero.

- `cpu_time_100ns`: cumulative current-process kernel plus user CPU time from
  `GetProcessTimes`, in 100-nanosecond units. CPU percentage requires a delta
  across snapshots divided by elapsed wall time; dividing by logical CPU count
  additionally normalizes to total machine capacity. The snapshot itself does
  not report utilization.
- `working_set_bytes`: current-process working set from `GetProcessMemoryInfo`.
- `private_bytes`: current-process private committed bytes from
  `PROCESS_MEMORY_COUNTERS_EX::PrivateUsage`; this is not private working set.
- `gpu_local_usage_bytes`: current-process local-memory-segment `CurrentUsage`
  on node zero of the rendering adapter, queried through `IDXGIAdapter3` when
  supported. Unified-memory hardware may report a different memory placement
  from discrete GPUs. This is neither GPU utilization nor adapter-total usage.

`GpuPreview::frame_pool_stats()` returns lifetime `u64` counters:
`texture_allocations`, `frames_rendered`, and `pool_exhaustions`, alongside
`current_capacity: usize`, `current_width: u32`, and `current_height: u32`.
Counters use saturating arithmetic. Allocations count successful native texture
creations, including textures subsequently retired or discarded after a later
allocation/view error. Rendered frames count accepted clears; exhaustion counts
only valid nonzero render attempts that find all current pool resources leased.
Invalid arguments and zero-size attempts do not count as exhaustion.

The first valid size allocates three textures. Repeated rendering at that size
reuses those resources without per-frame texture allocation, CPU readback,
query polling or forced GPU flushes. Changing size creates another three-slot
pool, while retained old frames preserve their original resources and pixels.
Counters themselves add no native resource, allocation or synchronization.

`present_frame_in_rect(x, y, display_width, display_height, &frame)` keeps the
swap-chain buffers at the source frame size, sets the owned child window to the
display rectangle and lets DXGI scale the output. The GPU copy retains matching
source/destination layouts. Zero display dimensions return `Ok(false)`; oversized
rectangles and foreign-device frames fail before any copy. Existing
`present_frame` delegates using source dimensions, and `draw` preserves its
existing contract. Presentation remains synchronized to the existing interval.

GPU timestamp queries are not implemented in this milestone. GPU execution
latency and utilization therefore remain unavailable; CPU submission timing,
wall frame duration and vsync waiting must not be labeled GPU execution time.
Capture, audio, codecs and streaming remain outside this preview workload.

Native tests verify warm-up allocation stability, accepted-frame and exhaustion
counter semantics, cumulative counters across resize, retained pixels, fixed
source dimensions with a smaller display rectangle, available process
measurements and nondecreasing cumulative CPU time. No performance threshold
or cross-platform parity claim is established by those semantic tests.
