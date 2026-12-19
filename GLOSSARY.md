# Reactive Notes

People write ordinary notes and use their text as input for personal tools.

## Language

**Note**:
A document that remains useful as plain writing even when its contents also drive calculations or interactive tools.
_Avoid_: App, workspace

**Derived View**:
A reactive projection of a Note, shown as a card in the writing canvas. Rendering never edits the Note. Explicit Live adjustments can edit uniquely bound numbers; What if previews them until committed. Ephemeral by default; persists only when explicitly pinned.
_Avoid_: Copy, rewrite

**Inline Annotation**:
A subtle, deterministic, read-only cue displayed alongside a Note's text (such as a live arithmetic result) without shifting or mutating the underlying writing.
_Avoid_: Widget, popup

**Suggestion**:
A non-intrusive offer derived from a Note's content or selection that materializes a Derived View or action only when explicitly accepted by the user.
_Avoid_: Auto-action, interruption

**View Spec**:
A deterministic, inspectable specification that defines how to extract data from a Note, compute results, and render a Derived View locally without calling AI on every edit.
_Avoid_: Prompt, script

**Dependency Graph**:
The directed graph of reactive relationships within and across Notes that tracks which Inline Annotations and Derived Views must be invalidated or recomputed when text changes, while detecting and breaking cycles.
_Avoid_: Link tree, call stack
