# Buffer diagnostics

Status: Experimental. Hosted TUI assembly installs the Fipe producer.
[Declaration](src/lib.rs), [Fipe rendering](client.diagnostics.fipe).

A **draft** is the Client's editable Buffer at `/self/dev/buffers/N`.
A **content generation** is its Buffer-owned counter, advancing on every
content change, including pending edits, undo, redo and reload, whether or
not syntax is available. It is not the coalesced History revision or file
mtime. A **snapshot** is all diagnostics checked against one such generation.
`client.draft.generation()` supplies that counter without a syntax provider.

## Resource and record

`/self/diagnostics/N` is a read-only rd for that draft. The Client diagnostics
provider owns one installed `Snapshot { version, records }`; adapters supply
Fipe analysis now and Code's language-server diagnostics later. Composition
selects one checker and additional read-only Snapshot sources for each
Buffer. The hosted assembly selects `fipe` checks and `fipe.run` cell Faults
from `/self/notebook/N/diagnostics`. Generic diagnostics merges them off
drawing, with no Fipe or notebook implementation dependency.
A record contains a producer `source`, `from`, `to`, optional `code`,
`severity`, `message` and `related`. The rd identifies the Buffer; source is a producer
label, not a filename. Imported-file diagnostics belong to their own Buffer,
never to the active Buffer's byte coordinates.

`from..to` is half-open, in UTF-8 bytes of the exact snapshot. Require
`from <= to <= source byte length` and scalar boundaries. An empty range
anchors a point; EOF is valid. Clients derive line/column from that version's
text, never from the current text after a later edit. Code adapters convert
LSP's negotiated position encoding and document version before publication.

Severity uses LSP values: 1 error, 2 warning, 3 information, 4 hint. Fipe's
current errors map to 1, its warnings to 2; no severity is inferred from
message text. `code` uses the existing Sequence wire type, bounded to one
UTF-8 string: zero items is absent, one item is present. There is no Option
wire type and no empty-string sentinel. Stable Fipe codes can fill it later.

The declaration bounds a snapshot to 64 records, each producer/code to
256 UTF-8 bytes and each message to 4096 UTF-8 bytes. Each record may
carry up to eight related locations with a source locator
(up to 256 bytes), half-open from/to byte offsets and message (1024 bytes).
Related source is a canonical source URI, or a Client draft path for a
source without a URI; it differs from the primary producer label. LSP
relatedInformation and Fipe secondary locations use this same shape.
Related locations describe the analysis-time source, may be in another
file, and are not current-version Buffer decorations or automatically
applied edits. Recheck their source before navigation. This bounded shape
keeps even the largest Snapshot below one MiB of encoded data.
These are protocol bounds. Invalid spans/severities/encoding and exceeded
bounds return Invalid, not silent truncation or a clean snapshot. No partial analysis is
published as complete. A successful snapshot with no records means no current Buffer diagnostics.

## Scheduling and lifecycle

Checking runs off the frame on an immutable source snapshot after a 150 ms
trailing edit debounce; opening a Buffer schedules the same check. Edits
immediately invalidate the installed snapshot. Configuration changes also
invalidate earlier checks when the Buffer bytes stay unchanged. One check
may run and one
latest pending snapshot may wait per Buffer; another edit replaces the
pending one. Reads and drawing never run or advance analysis. Host assembly
provides the worker; portable Client contracts stay no_std + alloc.

Before installing a reply, compare its resolved draft identity and content
generation with the live Buffer. Discard stale replies, even after close and
reopen under the same N. Closing retires the diagnostics rd, drops pending
work and prevents later publication. A non-preemptible dev.2 check may finish
and be discarded. Analysis never accepts names into the notebook Session.
Fipe checks use isolated state with the same host declarations/import inputs.

Read and `snapshot()` return Busy until a current result is available;
a failed check exposes its failure rather than a false-clean result.
Read names the failed current version and error, then retains the previous
snapshot under a separate `previous snapshot:` header and its own version.
`snapshot()` returns the current failure; old records are never drawn.
Closing a draft yields Gone. Publishing, invalidating or failing emits Modify
on diagnostics and its looks provider so a Client redraws. A successful
result replaces the old producer's records atomically. Deterministic order
is by from, to, severity, source, code and message.

## One rd for people and agents

`snapshot()` needs READ and returns the typed Snapshot directly. Ordinary
Read returns UTF-8 presentation of that same installed snapshot. It begins
with `version: N\n`; each diagnostic then occupies one compiler-style line:

```text
main.fipe:12:7: error: cannot add String and U64
main.fipe:18:1: warning[W1]: ambiguous call
```

The grammar is `path:line:col: severity[code]: message`; omit `[code]` when
absent. Line and byte column are 1-based; tabs count as one byte and CRLF
advances at LF. Path is the draft's canonical name, or its scratch name.
Escape CR, LF, terminal controls and backslashes in path/code/message so
one record remains one line of inert text; do not truncate the stored record.
Severity names are error, warning, information, hint. Clean output has only
the version line. The typed snapshot preserves exact original messages.

The agent journey uses the same Client resources as the TUI:

```sh
reovim cli cat /self/diagnostics/0
reovim cli -c 'use client.diagnostics
diagnostics.snapshot (diagnostics.at /self/diagnostics/0)'
reovim cli -c 'use client.notebook
notebook.run_at (notebook.at /self/notebook/0) 0'
reovim cli -c 'use client.notebook
notebook.restart (notebook.at /self/notebook/0)'
```

The typed examples run in the owning Client's embedded CLI. An external
process uses the mirrored path with `reovim cli cat`; remote typed calls
through the Client proxy are not implemented yet. The native Client tests
exercise `snapshot()` directly through the same declaration.

These paths require the same Client scope/grants as the edited draft; N is
resolved from that Client's Buffer tree, not a global Buffer number. Typed
call results use the normal CLI presentation, with no private agent route.
Notebook's [existing declaration](client.notebook.fipe) owns run/result/reset
behavior. Reset is `restart()`. No notebook cancel call is currently
declared: runs are synchronous and restart returns Busy during a run.
Diagnostics checking does not change those execution semantics.

## Presentation

The implementation supplies underlines via [looks](client.looks.fipe),
using severity theme meanings, plus a message for the cursor's source line
through the Client message/status surface. At overlaps the highest severity
wins (smallest numeric value); multiple messages use snapshot order.
Zero-width diagnostics underline the next scalar when present; EOF has a
line message without a fabricated byte span. `]d`/`[d` navigate current
records by byte start. Messages and decorations use only current generations.
Signs and diagnostic virtual text wait for Chrome 4; no new layout mechanism
or Buffer text is introduced. Notebook output rows keep their existing owner.

## Runtime Faults and reset

Notebook owns retained cell Faults. A current Fault contributes producer
`fipe.run`, Error severity, its exact reason and a half-open byte span.
Exec v4 normalizes only the submitted namespace and valid submitted bytes;
notebook maps them to the cell's Buffer range. Foreign and earlier-cell
Faults stay named in run output and add no Buffer diagnostic. Faults carry
no VM stack trace. The checker adapter still emits no stable Fipe codes.

The runtime contribution lives while its run output is current. A clean
rerun or reset removes it; a moved or changed cell retires it permanently
until rerun. An unrelated edit that leaves the cell range and bytes intact
retains it under the new Buffer generation. Restoring old text can restore
historical output presentation, but does not revive a retired runtime fault.
A later check result does not erase a retained runtime contribution. The
combined Snapshot retains the same 64-record limit; overflow is an error,
never a truncated or false-clean publication.

Reset starts a fresh Session and clears its stored runs. Executor and
notebook reply resources retain the producing Session epoch: reads through
old rds or already-open handles return Stale after reset. Old completions
cannot install output. Synchronous active runs refuse reentrant run/reset
with Busy and preserve existing replies. This slice keeps synchronous
execution; responsive stepped runs are separate work. There is no claim
that ordinary input gets a frame during a long synchronous VM run.

## Owned checks and selected interfaces

Plugins submit owned `client.analysis.Input` bytes through
[client.jobs](client.jobs.fipe); hosted composition binds the producer
function to the shared host job primitive used by durable saves. No host
library is linked into the diagnostics Plugin. A Client without a backend
answers Unsupported. Neither a live Calls object nor a Session crosses
threads. The [owned message declaration](client.analysis.fipe) carries
source snapshots and requested resource paths, never a filesystem reader.

Missing inputs are captured through granted reads: at most 64 files,
8 MiB per source batch and eight rounds. Open drafts take precedence over
saved source, with Buffer generations fencing unsaved input. Dependency
bytes are cached by resolved rd and version; obsolete captures are pruned.
Changes to an observed open input invalidate dependent results. Filesystem
watching and proactive rechecks after an import changes on disk are outside
current support; a later Buffer/configuration change refreshes its inputs.

Fipe's `/self/fipe/interfaces` option is UTF-8 lines of
`module /absolute/native/path.fipi`, in dependency order. There is no
provider loading, filename-based identity, discovery, tilde or environment
expansion. For example, an init line may write:

```fipe
"demo.math /absolute/interfaces/arithmetic.fipi" | put /self/fipe/interfaces
```

The pinned checker parses these through public Declarations::module.
Invalid updates retain the last accepted declaration batch and report an
error diagnostic that names the failed interface. Missing/denied/invalid
source input instead fails the current check, retaining its older snapshot.
