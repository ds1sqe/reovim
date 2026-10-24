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
exec version 3 for typed diagnostic spans; Experimental older callers rebuild.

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

The [Client looks contract] is served at `/self/notebook/N/looks`.
`lines` places located values, diagnostic text and runtime faults below the
cell's last source line. Successful output is green, Err output and errors
are red. Each logical output line is one row, clipped to 4096 UTF-8 bytes;
controls other than tabs are replaced. At most 4096 rows are returned,
with `[output clipped]` replacing the last row on overflow. The TUI clips
rows to the window, scrolls them with source, and keeps its source cursor
visible. Rows take no cursor position and never become saved source.

Unrun drafts require no source read. For drafts with runs, the parsed cell
ranges and each run's stale flag are cached by the public `Info.mtime`.
`lines` and `runs` share that snapshot; an edit refreshes it once.
Runs retain their source cell bytes. A changed current cell range or content
makes its output dim; unrelated generation changes do not. Restoring the
same range and bytes makes the output current again. Removed cell indices
have no output anchor. `runs` maps exec diagnostic spans to Buffer bytes for
current cells; stale diagnostics keep their text but no longer paint source.
A runtime fault without coordinates marks the whole current cell. Run and
restart emit Modify on the looks node so idle displays redraw.

In Normal and Insert mode, `<S-CR>` runs the cell under the cursor and
moves to the first byte of the next cell's first source line. At the final
cell the cursor stays. `<C-CR>` runs in place. Plain Enter keeps its existing
meaning. Modified Enter requires a terminal reporting distinct keys through
the enhanced keyboard protocol; legacy CR cannot distinguish them.

`:FipeRun` runs in place; `:FipeRunNext` runs and advances. `:FipeRunAll`
runs source cells in order and stops after the first failed or refused cell.
`:FipeRestart` clears results and the current draft's accepted names.
Commands use the active draft, including scratch drafts. They are exported
in [commands.fipe](commands.fipe) for help and completion at the Vim surface.
The Vim host owns cursor movement; execution uses the public notebook API.

Default `bind` lines live in [Vim's init](../vim/host/init.fipe), applied
before user init. Edit `$XDG_CONFIG_HOME/reovim/init` (or
`~/.config/reovim/init`) to override them, for example
`bind <S-CR> FipeRun`. The same bindings apply to modified Enter in Insert;
there was no existing Insert binding for either key.

Notebook API v2 replaces Experimental v1. `run_next(byte)` returns a cell
encoding `Next { run, at }`: the completed `Run` and the next cell's first
byte, or the original byte at the last cell. `run_all()` returns a cell
encoding `Cells` with this invocation's summaries, including its first
failure. Both calls use one source snapshot and the existing draft session.
Running remains synchronous: no stepped execution API is declared until
Fipe supports resumable checking and whole-cell cancellation without
accepting names.

[Client looks contract]: ../../clients/core/api/src/lib.rs

[declaration versioning rule]: ../../Documentation/Design/00-core.md#declaration

## Limits

In the release `1 + 1` probe, `Session::line` checking/lowering costs about
0.2 ms per expression, scaling linearly; the first 25-line call takes about
18 ms. Larger cells exceed 16 ms; short-cell keyboard measurements do not
qualify long-cell latency.
