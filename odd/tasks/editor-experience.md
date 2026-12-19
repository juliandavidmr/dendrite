# Desktop note editor experience
Branch: `feat/note-editor-experience`; baseline: `0ed1d7c`; delivery: ask-on-risk (initial estimate ~500–700 authored lines; final feature slice 1,281 changed lines before this log update).
Runner: `cargo test --locked --offline -p notes-desktop`; GPUI runtime shaders are a local verification alternative when the Metal compiler is unavailable.

## Specs

1. S1 — “Debajo del cursor, un enlace discreto **«Probar una nota interactiva»**. Abre una nota de ejemplo aparte: calculás un total, cambiás una cantidad y ves qué se actualiza. Sin insertar contenido en tu nota ni pedir que configures IA.” The shipped UI copy is English.
2. S2 — “títulos visualmente diferenciados, listas que continúan con Enter y checkboxes clicables. Al seleccionar texto, una barra breve para **Negrita · Enlace · Convertir en**. Mantendría el Markdown como fuente y dejaría un editor de bloques completo para más adelante.”
3. S3 — “Aprovechar el `−/+` existente: al enfocar un número reconocido, mostrar el paso y permitir escribir un valor exacto. En *What if*, hacer explícito **qué cambió y qué se aplicaría**: `Harina: 500 → 750 g` y `Porciones: 4 → 6`, con **Aplicar** y **Descartar** ahí mismo. No sumaría sliders por defecto.”
4. S4 — “Un índice plegable de títulos para saltar entre secciones y una acción **«Ir al origen»** desde un resultado o una vista.”

## Tasks

- [x] T1 · S1 · inline · cd6dfde · Missing-method RED; recipe evaluation, source isolation and reopen test GREEN; RDD medium/under_budget.
- [x] T2 · S2 · inline · bf2185c · Parser/selection RED and GREEN; RDD medium/under_budget. macOS list continuation, checklist toggle, and Bold confirmed after wiring and layout fixes in 47ac8bc.
- [x] T3 · S3 · inline · db9f398 + 47ac8bc · Exact-value and change summary RED/GREEN; macOS recipe preview and discard observed.
- [x] T4 · S4 · inline · 47ac8bc · Split-row RED/GREEN; opening the outline and jumping to a recipe source observed in macOS.

## Log

- L1 — “De acuerdo con tus 4 recomendaciones. Procede a implementarlos”
- Existing staged changes in the original checkout are outside this feature. The feature worktree starts from its committed HEAD.
- Runtime correction: the GPUI Input Enter action is consumed before raw key listeners; capture the action to continue a list. GUI also exposed an overlapping diff pill and the empty-note demo initially rendering at the bottom.
- Verification on macOS: workspace tests 159 passed, no failures or ignores; desktop Clippy with warnings denied and desktop build passed with `--features gpui/runtime_shaders`. Default Metal compilation is unavailable on this host, and Windows/Linux were not exercised. The test app used a temporary SQLite database.
- Candidate through `47ac8bc` was assessed medium/under_budget; no native review transaction was started. Local branch only; no publish or merge.
