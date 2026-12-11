# Windows Phase 1
Objective: implement Phase 1 of `windows_plan.md` on `addWindowsSupport` without changing existing Mac behavior.
Route: inline implementation; read-only mapping and independent verification. Delivery: one feature branch, no push or PR. Checks: target/build-script probes, Windows build/tests, native preview smoke test; Mac runtime proof remains external.

## Specs
- S1: Implement the requested phase: "wey ya pedí 3 putas veces que hagas la fase 1". Scope is `windows_plan.md`, Phase 1 and its acceptance criteria.
- S2: Preserve the contribution boundary: "sí, debemos repestar todo el estandar original, solo añadir las folders para nuestro aporte."
- S3: Preserve the goal: "ahora, cual es el /plan para crear cada archivo respetando todo lo existente, intentando respetar al máximo el performance, y funciones."
- S4: Introduce Windows-native startup, safe FFI ownership, and a real GPU-backed preview without pretending the phase-2 engine is implemented. The vendored GPUI surface API is Apple-only; the bounded preview uses a native D3D11 child surface hosted by GPUI. This does not establish GPUI scene texture import or capture/encoder interoperability.
- S5: Existing Mac code paths, native dependencies and OAuth build settings must remain intact. Common modules not required by the bootstrap stay Mac-gated until their own engine/feature milestones; document their remaining native coupling.

## Tasks
- T1 [S1,S2,S5] inline: isolate target dependencies, linker actions, and startup; implemented in `24eba04`, Windows checks passed; Risk: item 5 (build configuration).
- T2 [S1,S3,S4] inline: implement safe Windows native frame/preview ownership and GPUI bootstrap; implemented in `24eba04`, hardware tests and three-frame smoke passed; Risk: item 5 (native platform integration).
- T3 [S1,S2,S5] inline: enable shared locale/logging through target-specific seams and document remaining common coupling; implemented in `24eba04`, shared-language/CLI tests passed; Risk: item 3 (shared helpers).
- T4 [S1-S5] independent verification: Windows build/runtime/source probes passed; manual visual inspection and native Mac runtime proof pending externally; Risk: items 3,5.

## Log
- L1: User request: "wey ya pedí 3 putas veces que hagas la fase 1".
- L2: Earlier phase authorization was mistakenly deferred while planning/scaffolding was committed. Implementation is now active.
- L3: Baseline is the current feature branch; `.atl` contains unrelated staged tooling files and must remain excluded from delivery.
- L4: Mapping confirmed that GPUI's `surface()` and pixel-buffer scene payload are Apple-only. Windows `HasWindowHandle` permits a separate native child preview without changing the vendored renderer.
- L5: Native preview is a diagnostic infrastructure milestone, not a completed Windows streaming application. Capture, encoding, persistence, OBS import, Twitch wakeup sockets and full UI portability remain visible follow-up work.
- L6: Initial dependency fetch reproduced the existing Windows Schannel revocation-check failure. A command-scoped Cargo `http.check-revoke=false` retry retains TLS certificate/hostname validation and does not modify global configuration.
- L7: Local tracking is authoritative for this work. No persistent-memory writes are made under the session memory policy.
- L8: Build-script RED reproduced Windows emitting the Apple linker action while Mac-linker and OAuth-precedence tests passed. All three passed after target gating.
- L9: Windows native frame test initially rejected a one-byte RGB UNORM rounding difference (127 versus 128). Corrected the test to permit one RGB quantization step while preserving exact opaque alpha; the hardware path itself was unchanged.
- L10: `cargo check --locked --offline`, `cargo test --workspace --locked --offline` (9 tests) and `cargo build --locked --offline` passed. Expected unused settings-language members remain because the Windows settings UI is not connected.
- L11: Real bootstrap smoke passed on Windows 10 Pro 19045 x86-64 / NVIDIA GTX 1080: three frames presented, exit 0. Native tests also exercise texture pixels, resize and child-window release.
- L12: Automated visual inspection was unavailable: both computer-use entry points reported a missing native pipe. Manual visual inspection and native Mac runtime proof remain pending; no screenshot result is claimed.
- L13: No source writers were delegated: the understood implementation remained inline. A per-action worker ran the long Windows test/build checks; independent risk verification is next.
- L14: Independent verifier found no change-caused blockers for S1-S5 within the documented preview boundary. Baseline/candidate Mac build-script exit/stdout/stderr match exactly with fake OAuth fixtures; effective native/root Mac dependencies and existing startup match. Independent copied executable smoke and native GPU test passed.
- L15: Parent repeated `cargo test --test build_target --locked --offline` after final build-script normalization: 3 passed. Source equivalence checks confirm the Mac main/helper and native dependency specifications are unchanged; all 24 Phase 2 placeholders remain empty.
- L16: The native ownership unit, bootstrap, target wiring, regression tests and their documentation form one coherent integration commit. The approximately 400-line guideline is advisory; splitting the shared resource contract from its only caller and lifecycle tests would leave an unverified intermediate integration.
- L17: Source work committed locally as `24eba04` (`feat(windows): add native GPU infrastructure preview`). RDD remains globally disabled; no native review transaction was started. No push or pull request was requested or performed. Unrelated staged `.atl` files were preserved.
- L18: Automatic approval review rejected the bounded PowerShell cleanup of the task-generated system-temp probe directories/logs (blocked by policy, no more specific reason supplied). Scratch remains outside the repository, including `midulive-phase1-verify-vxwrk0e6`; no alternate deletion mechanism was used.
