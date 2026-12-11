# Windows Phase 2: Frame Foundations
Objective: implement the first dependency milestone of Phase 2 in `windows_plan.md`: `sys.rs`, `capture.rs`, and `gpu.rs`, exercised by the existing Windows preview.
Branch: `addWindowsSupport`. Delivery: one feature branch, no push/PR. Checks: deterministic clock/slot tests, native GPU ownership tests, workspace tests/build and existing preview smoke; Mac runtime proof remains external.

## Specs
- S1: Continue the requested work: "siguiente fase". Follow the existing incremental instruction: "los iremos llenando 1 por 1, copiando de mac la lógica pero respetando la infra para windows". This coherent milestone is Phase 2, row 1, not a claim that all remaining engine files are implemented.
- S2: Respect the original requirement: "respetando todo lo existente, intentando respetar al máximo el performance, y funciones."
- S3: Provide native GPU frame ownership and bounded reusable buffers. A frame retained by a consumer must never be overwritten; exhaustion must not block or grow the pool. Retired frame resources survive resize until their last consumer releases them.
- S4: Preserve the Mac latest-frame and scheduled-frame behavior: cheap clones, monotonic generations, PTS-based presentation, bounded scheduling, standby pacing and dropping stale resources outside locks. Windows keys must represent Windows display/window identities rather than Apple IDs.
- S5: Provide drift-free video ticks/monotonic time and truthful GPU capabilities. Unknown codec/telemetry support must not be reported as confirmed hardware support. Retain the application's unsafe prohibition and existing CLI behavior.
- S6: Exercise these foundations through the existing preview while retaining its legacy draw contract and smoke command. No desktop capture, audio, encoding, streaming or generic protocol extraction in this milestone.

## Tasks
- T1 [S2,S3,S5] delegated: native immutable frame handles, bounded GPU pool, adapter capabilities and Windows `gpu.rs`; implemented in `fe44138`, native tests 2 passed; writer reason: independent native resource unit, disjoint from T2; Risk: items 4,5.
- T2 [S2,S4,S5] delegated: Windows `capture.rs` and `sys.rs`, deterministic behavior-first tests; implemented in `f59b2ae`, scheduling/clock tests 10 passed; writer reason: independent generic scheduling/clock unit, disjoint from T1; Risk: item 4.
- T3 [S1,S3-S6] inline: wire module facade and preview frame publication/consumption, update documentation; implemented in `817de2f`, workspace tests 20 passed, build and differential CLI probes passed; Risk: items 3,4,5.
- T4 [S1-S6] independent verification: native/generic tests, existing CLI differential probes, Windows build/smoke and Mac-source preservation passed; Mac runtime/visual proof remain external pending; Risk: items 3,4,5.

## Log
- L1: User request: "siguiente fase".
- L2: Baseline: `79b5744`. Existing staged `.atl` tooling is unrelated and must be preserved.
- L3: The original plan requires incremental connected milestones. Phase 2 has nine dependency rows; this delivery establishes row 1 before implementing acquisition or codecs.
- L4: Two bounded independent units will run together: native frame ownership and generic scheduling/clocks. Parent owns module wiring, bootstrap integration, Git and shared documentation.
- L5: Existing Windows preview/build/tests passed in Phase 1. RDD remains globally disabled. No global configuration changes, push or PR are authorized.
- L6: Both bounded writers loaded exact skills and observed RED before implementing their independent units. Parent checked edit surfaces and integrated only after both returned successfully.
- L7: Native tests cover retained clones, bounded exhaustion/reuse, resize retention, foreign-device rejection, GPU pixels, cross-thread release and original preview cleanup. Clock/slot tests cover identity, publication, PTS, queue eviction, out-of-lock destruction, standby and long-running frame grids.
- L8: Parent wired `render_frame -> FrameSlot<GpuFrame> -> present_frame` into the existing preview. New frames are produced on the shared 60-fps grid and only actual presentations increment the existing smoke counter.
- L9: Native risk assessment initially reported high/unassessable for undeclared untracked inputs. After staging the intended new files, assessment reported high, escalated item 4. RDD is disabled, so no review lifecycle was started; independent verification remains required.
- L10: `cargo check --locked --offline`, `cargo test --workspace --locked --offline` (20 tests) and `cargo build --locked --offline` passed. Future acquisition API dead-code warnings remain explicit, not suppressed.
- L11: Baseline/candidate executable comparisons for help, Mac-only selftest rejection, unknown-option rejection and the integrated GPU smoke match exit/stdout/stderr exactly. No capture, codecs or streaming support is claimed.
- L12: Current-size GPU pools are bounded to three textures; retained retired generations can keep additional VRAM alive, as documented. Cross-context/capture/encoder synchronization is not established by these tests.
- L13: Independent verifier found no reproducible change-caused blockers for S1-S6. Copied application unit tests passed 13/13 and native hardware tests 2/2 in fresh system-temp scratch; all four baseline/candidate CLI probes matched exact exit/stdout/stderr. Native smoke presented three frames on the NVIDIA GTX 1080.
- L14: Mac sources, common modules, dependency manifests, lockfile and build script remain unchanged in this milestone. Native Mac runtime and manual visual proof were not fabricated or repeated through unavailable tooling.
- L15: Task-generated scratch/logs remain outside the repository under the previously observed automatic recursive-cleanup restriction; no alternate deletion mechanism or global configuration change was used.
- L16: Parent repeated `cargo test -p midulive-platform-windows --locked --offline`: 2 hardware tests passed. Changes were committed in three bounded local units (`fe44138`, `f59b2ae`, `817de2f`). No push or PR was performed; unrelated staged `.atl` content was preserved.
