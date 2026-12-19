# Live interfaces — desktop editor
Branch feat/live-interfaces from e110e63; Cargo offline; ask-on-risk, forecast 900–1500 authored lines, feature-branch-chain, local only.
## Specs
S1 “1. Corrige todos los bugs y performance issues.” Prevent stale or misplaced calculations, restore suggestions on undo, retry failures, cache annotations and offsets, avoid redundant persistence and graph work.
S2 “2. Vamos por la A, pero tambien tomando la opcion C para permitir colapsar u ocultar la interface efimera junto con microinteraciones D.” Inline view, reactive collapsed summary, hide/restore and in-text numeric adjustments.
S3 “3. Aprobada tu decision.” Contextual presentation with user override.
S4 “4. Aprobada la arquitectura.” Bidirectional numeric bindings, validated source edits, preserve formatting and undo; never guess ambiguous or missing inputs.
S5 “5. Aplica los cambos sugeridos. El modo live y el what if, todo sin ser intrusivos y dañar la experiencia de uso.” Local preview, commit or discard scenarios; no autonomous edits.
S6 “Sigue hasta el final, sin mi confirmacion, refactoriza todo, no te preocupes por retrocompatibilidad”
## Tasks
- [x] T1 S1 Sol parallel: annotation correctness and control persistence in Desktop; RED → GREEN, 995bbbc + integrated UI flush.
- [x] T2 S4 Sol parallel: safe source bindings and atomic text patches; RED → GREEN, 995bbbc + ambiguity guard.
- [x] T3 S1 Sol parallel: suggestion lifecycle and render costs; 039d450; desktop tests passed.
- [x] T4 S4 S5 Sol parallel: integrate Live and What if with editor history; 039d450; desktop tests passed.
- [x] T5 S2 S3 Sol parallel: in-document presentation and microinteractions; 039d450; desktop tests passed.
- [x] T6 S1–S5 independent verification, Luna mechanical checks; 039d450; desktop tests passed.
## Log
L1 1. Corrige todos los bugs y performance issues.
2. Vamos por la A, pero tambien tomando la opcion C para permitir colapsar u ocultar la interface efimera junto con microinteraciones D.
3. Aprobada tu decision.
4. Aprobada la arquitectura.
5. Aplica los cambos sugeridos. El modo live y el what if, todo sin ser intrusivos y dañar la experiencia de uso.

Arma un plan por etapas y ejecutalo, apoyate de subagentes con modelos como Sol para las tareas de desarrollo, y para las tareas de bajo o nulo razonamiento, mecanicas y faciles usa Luna 6.
L2 Preserve preexisting fast-mode debounce and notes-ai changes. Parallel T1/T2 have disjoint files and independent tests.
L3 T1/T2: 38 desktop tests passed, git diff --check clean. Existing unrelated changes committed externally as a04e623 on current branch; do not rewrite. 648 authored code lines before tracking. Assessment requires untracked inventory. Await chain decision before first commit.
L4 2026-12-18 Sigue hasta el final, sin mi confirmacion, refactoriza todo, no te preocupes por retrocompatibilidad
L5 S6: feature-branch-chain, no remote. Concurrent external staging includes T1/T2; preserve index. T3 mod.rs, T4 live.rs/app_state.rs, T5 derived.rs/inline.rs, parent joins. Risk 1 editing existing notes, 4 async ordering.
L6 T1/T2 incorporated externally in 995bbbc. T3/T4/T5 joined by parent. 43 desktop tests passed including ambiguity RED→GREEN and UTF-16 offsets. T6 pending independent checks; native GPUI interactions not tested. Risk 1,4.
L7 Local slices: a04e623..995bbbc (bindings, annotations), 995bbbc..039d450 (coupled UI integration and docs); both committed by another actor in the shared checkout. Combined diff +2357/-801 including formatting and unrelated icon changes. No remote delivery. Full locked offline workspace tests, desktop build and Clippy passed. Independent scratch: 43 desktop tests plus 64 Unicode combinations passed. No reproduced blocker. Native process started against a disposable database; computer-use pipe failed, so visual placement, pointer/undo and timing remain unchecked. Native assessment high (1,4); not an approval.
L8 Review fixes: cached live view evaluation (avoids per-frame SQLite/binding recomputation), rounded inline steppers and normalized -0.0, retained What-if preview on commit error and guarded against in-flight AI view jobs, added slider sync guard and gated mouse-up flush, and added contextual Inline/Drawer placement with user override (S3). 47 desktop tests, workspace Clippy (-D warnings), and desktop build passed.
