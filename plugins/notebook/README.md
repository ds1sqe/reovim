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
exec version 4 for typed check and runtime diagnostics; Experimental older
callers rebuild.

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
Generation is the draft's public content generation, checked before and
after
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
preserving environment and Buffer bytes. A synchronous call answers `Busy`;
a cooperative run is interrupted before reset.
Notebook `restart()` also clears stored runs. Replies retain the Session
epoch that produced them; after restart they read as `Stale`, including
through an already open handle, until the caller closes them. The Buffer
contains only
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
ranges and each run's stale flag are cached by the Buffer-owned content
generation.
`lines` and `runs` share that snapshot; an edit refreshes it once.
Runs retain their source cell bytes. A changed current cell range or content
makes its output dim; unrelated generation changes do not. Restoring the
same range and bytes makes the output current again. Removed cell indices
have no output anchor. `runs` maps exec diagnostic spans to Buffer bytes for
current cells; stale diagnostics keep their text but no longer paint source.
Runtime Faults never paint the whole cell as a coordinate substitute. Run
and restart emit Modify on the looks and diagnostics nodes so idle displays
redraw.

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

The app applies defaults, then any user init, before drawing the first frame.
The first visible editor frame is ready for input, including notebook keys.

Notebook API v4 replaces Experimental v3. `run_next(byte)` returns a cell
encoding `Next { run, at }`: the completed `Run` and the next cell's first
byte, or the original byte at the last cell. `run_all()` returns a cell
encoding `Cells` with this invocation's summaries, including its first
failure. Both calls use one source snapshot and the existing draft session.
The synchronous calls and REPL use the same prepare/resume/finalize engine
as stepped execution. A surface admits one execution at a time.

[Client looks contract]: ../../clients/core/api/src/lib.rs

[declaration versioning rule]: ../../Documentation/Design/00-core.md#declaration

## REPL Buffer contract

The REPL command and input handling use the existing exec,
notebook and Client looks APIs, with no additional service declaration.

An **entry** is the editable source at the end of a REPL transcript.
Sharing applies to a `.fipe` source or a draft with notebook runs; other
drafts open standalone REPLs.
`:FipeRepl` opens a disposable, source-less scratch draft. From a notebook,
it binds that notebook draft's surface and resolved rd identity; elsewhere
it binds its own scratch draft's surface. Opening from a REPL preserves
its binding. The REPL owns no interpreter or Session: entries go through
`exec.line` on the bound surface. Its display name is `[Fipe REPL N]`,
where `N` is its transcript draft's numeric name; this does not rename
the draft's canonical path.

The transcript contains entered source and output as Buffer text, followed
by the final entry. The prompt is `fipe> `. Prompt presentation is excluded
from submitted source. Entry and output ranges are tracked through edits;
prompt-looking output never establishes an entry boundary. Client looks
byte spans style prompts, successful output green, and Err output,
diagnostics and runtime faults red. The output sanitization and clipping
bounds above apply. REPL output uses no notebook virtual output rows.
Diagnostic spans map into their submitted source ranges.

Ordinary Vim editing, movement and copying apply throughout the transcript.
Insert-mode Enter at the end of the final entry submits that entry as
written, appends its result and starts a fresh entry. Elsewhere Enter keeps
its ordinary editing or movement meaning. Editing an earlier entry or
output never executes it. A failed entry appends its diagnostic and leaves
previously accepted names available.

For now, write multiline entries with ordinary Vim editing: Normal `o` or
`O` inside the entry adds a line, and pasted source retains its newlines.
Insert-mode Enter at the entry's end submits all its source together.
Incomplete input returns Fipe's own diagnostic. No continuation prompt is
drawn. Fipe's published REPL holds ordinary entries until a blank line,
but its continuation detector is private and its `Repl` owns a Session.
Automatic continuation depends on a Fipe-owned pure continuation query;
the editor must neither copy that detector nor create another interpreter.
Once that query exists, Enter on incomplete input will insert a newline
and display `....> ` for continuation, including Fipe's line joins and
open constructs. Complete entries will still submit on Enter.

Up/Down in the final entry recall this REPL's submitted nonblank entries,
including failures, using prefix search and restoring the input held before
the walk, as in [the shared line editor](../../clients/sh/src/line.rs).
In multiline input, history starts only at its first/last row; other rows
retain vertical movement. Outside the entry these keys remain ordinary
Vim movement. History belongs to this REPL, independently of notebook runs.

`:FipeRestart` in a shared REPL calls the bound notebook's restart, clearing
its runs as well as accepted names. A standalone REPL uses `exec.restart`
on its own surface. Both keep transcript and history and append a restart
notice. Closing the bound notebook draft invalidates the binding: submit
and restart report a closed session while retaining the transcript. There
is no fallback Session, and a replacement at the same path cannot inherit
the binding.

Closing a shared REPL closes only its transcript draft. Closing a standalone
REPL also retires its surface through the existing draft lifecycle and lazy
exec cleanup. Leaving or closing a REPL never prompts to save its disposable
transcript; ordinary scratch and notebook save guards keep their policies.
A write in the REPL reports that it has no source target and never writes
the bound notebook's file. Notebook writes still save only notebook source.

The REPL retains the 16 ms input-to-frame limit. This contract establishes
no latency evidence; synchronous long-entry execution has the same limits
as notebook cells below.

## Limits

In the release `1 + 1` probe, `Session::line` checking/lowering costs about
0.2 ms per expression, scaling linearly; the first 25-line call takes about
18 ms. Larger cells exceed 16 ms; short-cell keyboard measurements do not
qualify long-cell latency.

## Runtime diagnostics

`/self/notebook/N/diagnostics` offers the shared read-only
`client.diagnostics.snapshot()` operation for composition. It supplies only
current, locatable runtime Faults; `/self/diagnostics/N` owns the combined
compiler-line Read, looks and navigation. Exec v5's `LineResult.runtime`
contains zero or one shared Diagnostic, local to the submitted source.
Notebook maps it to Buffer coordinates and the current content generation.
It does not parse the rendered fault string to recover positions.

The Fault reason remains visible below its cell. A clean rerun or restart
clears its diagnostic. Moving or changing the cell retires it; restoring
old bytes does not revive it. Unchanged cell ranges survive unrelated edits.
Foreign or earlier-submission Faults remain named output without fabricated
caller spans. Faults contain no owned VM frame trace.

## Stepped execution

`start(cell)`, `start_at(byte)`, `start_next(byte)` and `start_all()` return
an execution at `/self/notebook/N/execution`. Its `client.execution.state`
returns phase and actual VM stop count; `result()` returns `Busy` until
completion, then a reply encoding `Run`, `Next` or `Cells`, respectively.
Neither observation advances the VM. Closing an observer never cancels it;
the latest observation remains discoverable until the next start or draft
closure. Exec v5 also exposes `start(Line)` at the draft's exec surface;
its observation lives at `/self/fipe/executions/N` and returns `LineResult`.
Here `N` is the unique Session epoch, stable across starts until reset.

Composition owns checked programs, Machines and resource handles. It ticks
at most 128 moves globally, round-robin between surfaces, checking input and
its 2 ms elapsed allowance between moves. The tick is outside frame building.
Host requests use the owner's Calls; no Calls is retained across ticks.
An active cell shows `[running]`. Typed `<C-c>` interrupts the focused draft
before ordinary Vim/search handling; the key is consumed later in FIFO order
with its normal Vim meaning. Macro-fed keys retain their meaning. A `<C-c>`
typed after a queued focus change may interrupt the running cell and also
reach the newly focused window.
Interrupt withdraws this submission's accepted definitions and closes its
handles. Earlier accepted names remain usable; completed host effects remain.
The stopped Machine keeps private frames quiescent until next begin/reset.

Reset changes the Session epoch and refuses old observations and payloads
as `Stale`, including reset from a host callback. Async publication also
requires the same draft identity and unchanged executed cell range/bytes.
Edits in a later cell can proceed. Run-next moves only if the originating
view, draft, cursor and generation still match. Run-all stops on failure or
interruption. No run writes output into Buffer text.

**UNQUALIFIED phases:** checking, compilation/joining, one native stop,
owner host Calls, formatting and cleanup do not yield. The cooperative
allowance and 16 ms pure-loop qualification do not bound these phases.
Interrupt is handled only after such work returns. A host Call on a FIFO
can block the owner indefinitely. Fipe resumable checking/compilation and
abort of an open stepped unit, and owner blocking-I/O policy, require their
separate followups; this implementation claims no timer preemption.
