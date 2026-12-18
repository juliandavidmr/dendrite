# Notes runner

`extract_code_blocks` recognizes closed, top-level backtick and tilde fences
tagged `js`, `javascript`, `bash`, or `sh`. Ranges cover both fence lines, and
IDs are unique only within the extracted markdown snapshot. Extracting a block
never runs it. Only send `ManualUserClick` from the actual user-action handler.

The JavaScript subset runs without host capabilities or persistent state. It
supports scalar literals, read-only arrays with indexing and length, variable
declarations and assignments, arithmetic and comparisons, short-circuit
logic, conditionals, loops, named top-level functions, and `console.log`.
It is not an ECMAScript engine: there are no objects, mutable array methods,
closures, modules, or browser/Node APIs. Unsupported syntax fails instead of
falling back to another engine. Fuel bounds execution; source, nesting, value,
and captured output limits bound other costs. The last expression is returned
as JSON when defined; non-finite numbers and undefined array entries become
JSON null. JavaScript duration is deliberately zero on both targets.

Bash requires Unix with `/bin/bash` and is disabled unless explicitly opted
in. It is **not sandboxed**: only run trusted code. It starts with closed
stdin and a minimal environment, but still has the app user's permissions
and current working directory. Timeout terminates the shell's process group
and preserves captured output; it is not containment for processes that
leave that group. Captured stdout and stderr share one byte budget. Bash
cannot run on WebAssembly.
