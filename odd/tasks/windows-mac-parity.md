# Windows Mac Feature Parity
Objective: port the existing Mac product incrementally, reusing shared behavior and adapting native APIs. Branch: addWindowsSupport; baseline: 0e63d37.
Delivery: single-pr on the existing feature branch, coherent local work-unit commits, no push/PR/release authorization. Runner: cargo test --workspace --locked --offline; native probes explicitly when applicable. Forecast: substantially over 400 authored lines across multiple connected milestones; no size-only acceptance limit.

## Specs

- S1: "entonces que mamada hiciste cuando construimos esta versión de windows? te pasas de verga, construye todo eso, copialo de mac, poco a poco."
  Scope: the Mac parity areas identified in docs/windows/windows_plan.md: translated UI and language selection; scenes/preview/canvases; native sources and rotation; encoding/recording; audio controls; streaming recovery/multiple destinations; integrations/effects; configuration/import/update/delivery. Port working behavior from Mac, retaining existing Windows recording/streaming behavior. Prove connected milestones rather than marking empty modules complete. Native Mac execution and real-service/package proof require their actual environments and must remain explicitly unverified until observed.
- S2: "intenta replicar la ui distribution de mac en nuestra versión windows, respetando la adición que hicimos (de los btn get stream key y selector de streamings urls)."
  Scope: match the Mac top bar, preview stage, bottom dock (Scenes, Sources, Mixer, Destinations, Controls) and status strip as capabilities connect. Keep Popular streams to the right of RTMP and Get my Stream Key to the right of the key, directly below the preset selector. Layout must not pretend unsupported scene/preview actions already work.

- S3: "oye weon... en H:\DevCode\7. Rust\midulive estabas trabajando odd\tasks\windows-mac-parity.md y docs\windows\windows_plan.md ... en algún momento de todo el plan, te pedí "clonar" la ui de mac en la versión de windows.

La última vez que probé el proyecto hacía falta el 90% de esa ui. Termina lo que te pedí."
- S4: "sí, y, que toda la ui se auto ajuste al tamaño de la ventana, porqué si la hago más grande se quedan los botones junto sy apretados."

## Tasks

- T1 | S1 | delegated: parallel independent UI unit, parent recovery/integration | persisted-format verification passed; GUI acceptance pending | Reuse shared i18n, translate live controls and persist language compatibly; independent scratch settings tests 4 passed and shared i18n tests 3 passed; commit 0b8fdd5. Risk: item 1, additive language field in existing setting.json.
- T2 | S1 | delegated: parallel independent native capture unit, parent recovery/integration | verified native behavior; visual acceptance pending | Deterministic rotation tests and explicit three-monitor capture passed; UI guard/labels integrated; native implementation commit 54ae493. Risk: none.
- T3 | S1 | delegated model/persistence unit parallel with T7 audio unit | foundation verified; full editor seam pending | Shared config/history/clipboard and protected Windows config writes implemented in aa019ed; independent config/editing/native ACL verification passed. Full common editor still follows this foundation; no Engine stubs. Risk: items 2 and 3.
- T4 | S1 | delegated native window-capture unit parallel with T5 compositor foundation | in progress: real window capture | Add native window enumeration/WGC capture first, then connect the session/UI; camera and desktop cursor follow. Parent owns app-side integration. Risk: items 4 and 5, native capture lifecycle/API features.
- T5 | S1 | delegated independent compositor foundation parallel with T4 | in progress: CPU canvas correctness foundation | Reuse Mac scene/layout semantics for owned BGRA frame composition and colors, crop/transform/opacity correctness. Parent connects to scene UI/session later; final GPU path, transitions and multiple canvases remain pending. Risk: none for isolated new pure composition.
- T6 | S1 | inline unless independent parallel surfaces are established | pending | Native hardware encoding, GPU transport, HEVC and MP4/indexed recording; commit pending.
- T7 | S1 | delegated independent audio unit parallel with T3 | gain/mute/meters verified; voice DSP pending | Live control, real PCM peaks and compatible preferences implemented in f4d9e27; independent focused verification passed. Voice processing remains a later connected substep. Risk: items 1 and 4.
- T8 | S1 | inline unless independent parallel surfaces are established | pending | Multiple destinations, backlog rules, reconnect/resync and Enhanced Broadcasting; commit pending.
- T9 | S1 | inline unless independent parallel surfaces are established | pending | Accounts, chat/alerts, browser/media sources and background segmentation; commit pending.
- T10 | S1 | inline unless independent parallel surfaces are established | pending | Full profile/OBS import, updater/install/signing work and cross-platform acceptance; commit pending.
- T11 | S1-S2 | inline after T7 releases live.rs/core.rs | functional/structural verification passed; visual acceptance unavailable | Mac hierarchy and real preview connected in 6465872, preserving both destination helper rows. Full suite 126 passed/5 ignored, native preview probe and 19 independent focused checks passed. Computer Use native pipe unavailable; no screenshot acceptance claimed. Risk: item 4.

- T12 | S2-S4 | delegated parallel scene/source editing and output actions, inline responsive integration | 6789f00 | Responsive Windows studio and session-local scene/output controls verified. Full editor and visual acceptance pending. Risk: items 3 and 4, shared theme and async picker/session handling. Engram mirror pending.

## Log

- L1 (2026-12-14): "entonces que mamada hiciste cuando construimos esta versión de windows? te pasas de verga, construye todo eso, copialo de mac, poco a poco."
- L2: Existing Windows implementation is a basic separate live panel. Baseline full workspace suite: 69 passed, 4 ignored. Actual Mac execution and authenticated external services have not been exercised.
- L3: T1 and T2 have disjoint edit surfaces and each includes its behavior and tests; launch together for parallel implementation. T3 needs a read-only map before routing. Parent owns integration, documentation and Git. Memory mirror is pending because persistent-memory writes are not authorized by the higher-priority session policy.
- L4 (2026-12-14): "termina"
- L5: Both implementation workers stopped due a usage limit before their final handoffs. Parent captured current diff, verified all-target compilation, finished UI/native integration and ran the full workspace suite: 77 passed, 4 ignored. An explicit native probe captured all three attached monitors, including DISPLAY2 at 1080x1920. Pixel orientation has deterministic coverage; actual GUI/visual acceptance remains pending.
- L6: Language settings load legacy four-field JSON unchanged with System language, and round-trip all existing preferences plus language. Independent verification for Risk item 1 is unavailable due the interrupted execution; no verifier approval is claimed. Final deliverable is the first bounded parity increment, not the whole Mac port. T3-T10 remain pending with mapping evidence retained above.

- L7: Delivery commits: native rotated capture 54ae493; shared language and UI integration 0b8fdd5. Assessment tier high due named persisted-format item 1; receipt-driven review remains globally off. Independent verification is pending, not waived or passed. Workspace suite77 passed/4 ignored and all-target compilation passed. T3-T10 are not implemented.
- L8 (2026-12-14): "termina el port papi"
- L9: Independent T1 verification resumed successfully: four copied-executable settings tests and three shared i18n tests passed in isolated scratch, with legacy bytes unchanged and credentials absent. The prior verifier blocker is cleared for T1 only. Next parallel units have disjoint surfaces: shared project model/native private persistence (T3) and live audio controls (T7). The common Config currently imports Unix filesystem extensions inside save_seq; this must be adapted with Windows credential-file protection before enabling it on Windows.
- L10 (2026-12-14): "intenta replicar la ui distribution de mac en nuestra versión windows, respetando la adición que hicimos (de los btn get stream key y selector de streamings urls)."
- L11: Mac source layout is top bar (40), flexible preview, bottom dock (268; Scenes/Sources/Mixer/Destinations/Controls) and status strip (28). Destinations needs extra width for Windows helper-button rows. T7 surfaces are released; parent owns the sequential UI integration. Full common editor remains blocked on the platform-neutral engine/presentation seam, not on styles alone.
- L12: T3/T7 integrated full workspace suite: 122 passed/4 ignored; independent immutable scratch verification passed 56 focused tests. Commits aa019ed and f4d9e27. T11 layout/real-preview commit 6465872 passed 126 workspace tests/5 ignored plus an explicit native desktop preview test and 19 independent focused tests. Source-only hierarchy inspection is distinguished from unavailable visual acceptance.
- L13: Next parallel units are independent new behavior: native window acquisition (T4) and pure scene composition (T5). Native worker owns its exports/API features; compositor worker owns its single new engine module. Parent exposes existing pixel-copy helpers for reuse and owns all app-side integration, shared docs and Git.

- L14 (2026-12-15): oye weon... en H:\DevCode\7. Rust\midulive estabas trabajando odd\tasks\windows-mac-parity.md y docs\windows\windows_plan.md ... en algún momento de todo el plan, te pedí "clonar" la ui de mac en la versión de windows.

La última vez que probé el proyecto hacía falta el 90% de esa ui. Termina lo que te pedí.
- L15 (2026-12-15): sí, y, que toda la ui se auto ajuste al tamaño de la ventana, porqué si la hago más grande se quedan los botones junto sy apretados.

- L16: 6789f00 shares the Mac component theme and replaces fixed dock dimensions with proportional columns and compact tabs. The five panels, scene state, blank capture, preview and output actions ship together because the view requires all modules to compile. 1,257 changed lines, single-pr strategy. Review mode disabled globally. Existing native capture/compositor changes and the partially staged task log remain separate.
- L17: Missing Layout, Blank, Scenes and OutputMode failed before implementation. Final offline build succeeded, workspace tests 145 passed / 6 ignored. Independent scratch checks passed 16 panel tests and one hidden-feed test. Native Computer Use pipe unavailable. No rendered GUI, macOS or external service acceptance. Session-local scenes support one feed each. Layered editing, live scene switching, advanced dialogs and account panels remain pending. Engram host session not registered.
