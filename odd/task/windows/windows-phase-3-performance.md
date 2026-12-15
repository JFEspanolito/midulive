# Windows Phase 3: Preview Performance
Objective: implement Phase 3 measurements for the current Windows preview without claiming unimplemented capture/codec/audio workloads.
Branch: `addWindowsSupport`. Route: two independent bounded writers for native telemetry and pure benchmark logic; parent integrates CLI/preview. Verification: deterministic tests, native hardware tests, full Windows build/tests and timed benchmark runs. No push/PR.

## Specs
- S1: User authorization: "hay algo que hacer para esos risk ? si no, fase 3 go." Existing risk categories have no reproducible unresolved blockers after the Phase 2 tests/review; native Mac and manual visual proof remain external pending.
- S2: Follow `windows_plan.md`, Phase 3: preserve GPU residency, bounded current-size buffer reuse, pacing and truthful measurements for the implemented preview. Phase 2 rows 2-9 remain pending.
- S3: Provide an explicit Windows preview benchmark with a fixed GPU-test-frame workload, bounded duration/resolution, warm-up, frame/FPS/latency distributions, skipped ticks/pool exhaustion and measured process/memory data. Unavailable GPU/audio/codec metrics must be unknown, never fabricated zeroes.
- S4: Measure without per-frame native resource allocation, busy polling, synchronous pixel readback, forced production GPU flushes or unbounded sample storage. Native calls remain in the native crate and on their appropriate thread.
- S5: Preserve existing Mac code and Windows CLI behavior except documenting the new command in help. Invalid benchmark arguments must fail explicitly; smoke and unfinished-command rejection remain unchanged.
- S6: Record actual hardware, workload, timing/CPU normalization, test outcomes and limitations. Do not infer performance parity from different hardware or treat the preview as a streaming benchmark.

## Tasks
- T1 [S2-S4,S6] delegated: native CPU/RAM/GPU-memory snapshots and pool counters implemented in `d94dd59`, native tests 3 passed; GPU execution timing explicitly unavailable; writer reason: independent native telemetry unit; Risk: item 5.
- T2 [S3-S6] delegated: pure bounded benchmark parser, accumulator and serializable report implemented in `2604dc3`, deterministic tests 6 passed; writer reason: independent pure measurement unit; Risk: none until integrated.
- T3 [S1-S6] inline: benchmark CLI/preview integration, fixed workload/warm-up and real samples implemented in `0ce6e6a`; final workspace tests 28 passed and build passed; Risk: items 3,4,5 (existing CLI/native calls and bounded asynchronous watchdog).
- T4 [S1-S6] independent: compatibility, metric correctness, lifetime/nonblocking checks and real benchmark verification passed; unavailable Mac/release/visual/full-pipeline proof remains explicit; Risk: items 3,4,5.

## Log
- L1: User request: "hay algo que hacer para esos risk ? si no, fase 3 go."
- L2: Baseline: `d0b7e4b`. Keep unrelated staged `.atl` tooling untouched. No source changes are justified merely by a risk category.
- L3: This phase measures the existing GPU preview. Audio/video drift and full capture/streaming recovery cannot be measured before those engines exist; leave them explicitly unavailable.
- L4: Parallel units have disjoint edit surfaces: native crate telemetry and a pure application measurement module. Parent owns bootstrap, entry-point wiring, CLI regression tests, shared plan/docs and Git.
- L5: Both writers observed RED before implementation. Native APIs passed 3 hardware tests; pure parser/accumulator passed 6 deterministic tests. Parent integrated start/end snapshots, a one-second warm-up, a bounded watchdog, fixed source sizing and JSON output while preserving the original CLI modes.
- L6: Initial full Windows checks passed 28 tests and the build. A 720p sample was near 59 FPS; an isolated 1080p sample was near 30 FPS with sub-millisecond submit wall time and no allocation/exhaustion. No GPU bottleneck was assumed.
- L7: Read-only mapping found GPUI's default approximately 30-FPS inactive/low-power frame limits before callbacks. Native submit did not support a double blocking-vsync explanation. Only the explicit benchmark now disables the inactive-window limit and records GPUI active/power/thermal context; normal application and system policies remain unchanged.
- L8: Final controlled five-second samples reached 60.15 FPS at 720p and 60.13 FPS at 1080p, with zero skipped ticks, source-texture allocations or pool exhaustion during measurement. CPU was approximately 11.86% on a one-core normalization in this development build. Raw reports and environment/scope are committed documentation inputs, not production thresholds.
- L9: One initial consecutive 1080p invocation closed early with invalid-window-handle messages and returned nonzero. Isolated and final controlled runs completed; no cause or screenshot proof was invented. The incident remains documented.
- L10: Source/copy/lease behavior remains GPU-resident. Metric snapshots occur only at measurement boundaries. Sample vectors reserve fixed capacity and report discarded observations; no production timing-query polling, GPU flush or CPU pixel readback was added.
- L11: Final source includes benchmark-only inactive-limit control and observed GPUI scheduling context. Full Windows test/build recheck passed: 28 tests, no compiler errors. Missing GPU execution/utilization and A/V metrics remain null. Native Mac, full pipeline, release-profile and screenshot verification are not claimed.
- L12: Independent verifier found no reproducible change-caused blockers for S1-S6. Copied application/native tests passed 19/19 and 3/3, old CLI outputs matched, invalid options failed before a window, and both one-second benchmarks emitted valid JSON after warm-up with 61 boundary-counted frames and zero new textures.
- L13: Parent repeated the six pure benchmark tests after final verification: all passed. Code was committed locally in native counters (`d94dd59`), pure reporting (`2604dc3`) and controlled runtime/samples (`0ce6e6a`) units. No push/PR was performed; unrelated staged `.atl` content remains untouched. RDD stays globally disabled.
- L14: Large copied baseline/verifier executables were removed using literal, nonrecursive file deletions. Small diagnostic logs remain outside the repository; final build artifacts and committed raw benchmark reports were preserved.
