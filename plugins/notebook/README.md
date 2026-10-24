# Notebook contract

The notebook Plugin is a Client service at `/self/notebook`. A lookup of a
live draft name `N` exposes the `notebook` declaration at
`/self/notebook/N`. Scratch drafts are included.
The declarations and wire bounds live in
[client API](../../clients/core/api/src/lib.rs).

A **surface** is the existing canonical path `/self/dev/buffers/N`, naming
one Client draft, not the server Buffer or its file. A granted cli,
notebook or REPL caller can use that same surface with `/self/fipe/exec`.
Path knowledge grants no authority. Sessions use the existing Fipe Executor;
there is no second interpreter. The [declaration versioning rule] requires
exec version 2 for restart; Experimental version 1 callers must rebuild.

When a draft closes, its path stops resolving. Fipe reaps its session,
queued work and exports on the next service call, checking the resolved rd
identity as well as the path so a replacement never inherits a session.
Notebook nodes and records retire on the next lookup/call. Closing an
output cell retires that reply, without deleting the stored run.

A **cell** is a half-open UTF-8 byte range in the draft. A line beginning
`# %%` starts a cell; its delimiter line is excluded from executed text.
Text before the first marker is a cell unless empty. No markers means one
whole-file cell, including an empty file. Indices are zero-based. A marker
line selects its following cell, and EOF selects the final cell. An index
or byte offset beyond the draft is `Invalid`.

`run(cell)` and `run_at(byte)` return a cell encoding `notebook.Run`: the
cell index, byte range, observed Buffer generation and `exec.LineResult`.
Generation is the draft's public `Info.mtime`, checked before and after
reading bytes; a changed snapshot returns `Stale`. Located result lines
are relative to the submitted cell. Presentation maps them to Buffer lines.
A refused or failed evaluation does not accept names; its result remains
available. Re-running an accepted definition shadows its earlier binding.

`cells()` returns a cell encoding `notebook.Cells`: the latest completed
attempt for each executed cell, ordered by cell index. Unrun cells are
absent. Each `Ran` summary holds its index, range, generation and tier.
`result(cell)` returns a cell encoding the stored `Run`; an unrun cell is
`Invalid`. Fetching results separately keeps large outputs out of the
summary reply. Re-running replaces that cell's stored result.

`exec.restart(surface)` drops accepted names, exports and queued work,
preserving environment and Buffer bytes. A running surface answers `Busy`.
Notebook `restart()` also clears stored runs. The Buffer contains only
source text; runs and output are Plugin state and never saved to its file.

The [Client looks contract] declares display-only rows for notebook output
and other Plugin annotations. This Plugin does not serve them yet, and the
TUI does not draw them. Running remains synchronous: no stepped execution
API is declared until Fipe supports resumable checking and whole-cell
cancellation without accepting names.

[Client looks contract]: ../../clients/core/api/src/lib.rs

[declaration versioning rule]: ../../Documentation/Design/00-core.md#declaration

## Limits

In the release `1 + 1` probe, `Session::line` checking/lowering costs about
0.2 ms per expression, scaling linearly; the first 25-line call takes about
18 ms. Larger cells exceed 16 ms; input-to-frame latency is unmeasured.
