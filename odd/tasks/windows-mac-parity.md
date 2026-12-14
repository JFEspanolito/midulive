# Windows Mac Feature Parity
Objective: port the existing Mac product incrementally, reusing shared behavior and adapting native APIs. Branch: addWindowsSupport; baseline: 0e63d37.
Delivery: single-pr on the existing feature branch, coherent local work-unit commits, no push/PR/release authorization. Runner: cargo test --workspace --locked --offline; native probes explicitly when applicable. Forecast: substantially over 400 authored lines across multiple connected milestones; no size-only acceptance limit.

## Specs

- S1: "entonces que mamada hiciste cuando construimos esta versión de windows? te pasas de verga, construye todo eso, copialo de mac, poco a poco."
  Scope: the Mac parity areas identified in docs/windows/windows_plan.md: translated UI and language selection; scenes/preview/canvases; native sources and rotation; encoding/recording; audio controls; streaming recovery/multiple destinations; integrations/effects; configuration/import/update/delivery. Port working behavior from Mac, retaining existing Windows recording/streaming behavior. Prove connected milestones rather than marking empty modules complete. Native Mac execution and real-service/package proof require their actual environments and must remain explicitly unverified until observed.

## Tasks

- T1 | S1 | delegated: parallel independent UI unit, parent recovery/integration | partial: implemented and functionally tested; independent persisted-format verifier unavailable | Reuse shared i18n, translate live controls and persist language compatibly; language/default compatibility tests and full suite passed; commit 0b8fdd5. Risk: item 1, additive language field in existing setting.json.
- T2 | S1 | delegated: parallel independent native capture unit, parent recovery/integration | verified native behavior; visual acceptance pending | Deterministic rotation tests and explicit three-monitor capture passed; UI guard/labels integrated; native implementation commit 54ae493. Risk: none.
- T3 | S1 | inline after completed read-only mapping | mapped, implementation pending | Reuse common/config.rs, then extract platform-neutral engine/preview seams. Existing MainView directly consumes Mac pixel buffers, paint_surface and input hooks; Windows Session does not yet implement the persistent editor Engine. Do not enable the full UI through stubs. Commit pending.
- T4 | S1 | inline unless independent parallel surfaces are established | pending | Window/camera capture, cursor and remaining basic source types; commit pending.
- T5 | S1 | inline unless independent parallel surfaces are established | pending | GPU composition, transforms/crop, transitions and multiple canvases; commit pending.
- T6 | S1 | inline unless independent parallel surfaces are established | pending | Native hardware encoding, GPU transport, HEVC and MP4/indexed recording; commit pending.
- T7 | S1 | inline unless independent parallel surfaces are established | pending | Per-source gain/mute, meters and voice processing; commit pending.
- T8 | S1 | inline unless independent parallel surfaces are established | pending | Multiple destinations, backlog rules, reconnect/resync and Enhanced Broadcasting; commit pending.
- T9 | S1 | inline unless independent parallel surfaces are established | pending | Accounts, chat/alerts, browser/media sources and background segmentation; commit pending.
- T10 | S1 | inline unless independent parallel surfaces are established | pending | Full profile/OBS import, updater/install/signing work and cross-platform acceptance; commit pending.

## Log

- L1 (2026-12-14): "entonces que mamada hiciste cuando construimos esta versión de windows? te pasas de verga, construye todo eso, copialo de mac, poco a poco."
- L2: Existing Windows implementation is a basic separate live panel. Baseline full workspace suite: 69 passed, 4 ignored. Actual Mac execution and authenticated external services have not been exercised.
- L3: T1 and T2 have disjoint edit surfaces and each includes its behavior and tests; launch together for parallel implementation. T3 needs a read-only map before routing. Parent owns integration, documentation and Git. Memory mirror is pending because persistent-memory writes are not authorized by the higher-priority session policy.
- L4 (2026-12-14): "termina"
- L5: Both implementation workers stopped due a usage limit before their final handoffs. Parent captured current diff, verified all-target compilation, finished UI/native integration and ran the full workspace suite: 77 passed, 4 ignored. An explicit native probe captured all three attached monitors, including DISPLAY2 at 1080x1920. Pixel orientation has deterministic coverage; actual GUI/visual acceptance remains pending.
- L6: Language settings load legacy four-field JSON unchanged with System language, and round-trip all existing preferences plus language. Independent verification for Risk item 1 is unavailable due the interrupted execution; no verifier approval is claimed. Final deliverable is the first bounded parity increment, not the whole Mac port. T3-T10 remain pending with mapping evidence retained above.

- L7: Delivery commits: native rotated capture 54ae493; shared language and UI integration 0b8fdd5. Assessment tier high due named persisted-format item 1; receipt-driven review remains globally off. Independent verification is pending, not waived or passed. Workspace suite77 passed/4 ignored and all-target compilation passed. T3-T10 are not implemented.
