# Chrome contracts

Status: Experimental. The Client provides attached regions and context.
[chrome.rs](src/chrome.rs) owns wire types; [lib.rs](src/lib.rs) retains the
existing window, display, resolver and Buffer declarations.

## Terms and ownership

An editing window's `ask` and `view` identify what is edited. A chrome region
is an attached Plugin View beside it. An owner is the originating host's
callback rd for a minibuffer session. NONE means no rd (the Client api).

Plugins own bar text, line editing and notification policy. The host
owns region bindings, input dispatch and focus. The tui owns geometry,
clipping and painting. [Floating ownership](windows.md#floating-and-canvas-regions)
provides picker/which-key placement; their region and input APIs stay the same.
The declarations do not add a second shell, search or line editor.
## Facts the bars read

Each editing window has a READ `context` cell, encoded as
`regions::Context` holds mode, pending, recording, search, keymap, options
and folds. These are
source Rds, NONE if unsupported. A mode source is UTF-8 mode text;
pending is showcmd text; recording is a register name or empty; search
is an encoded Rd of a search whose fill is in progress, or NONE.
It names the search when filling starts and becomes NONE on completion,
cancellation or replacement. Each change emits Modify. A Plugin may keep
a separate held-view source for highlighting after cancellation.
Optional keymap/options Rds name supporting declared providers, otherwise NONE.
The optional [folds](folds.md) Rd names the editing owner's per-window
closed-interval snapshot; NONE means unsupported.
Bindings changing
emit Modify on context; values changing emit Modify on their source.
The host binds these sources from the current Plugin's optional children
named mode, pending, recording and searching. Bars read these facts without
a concrete resolver type or Plugin name. The plain READ `current` cell
beside context snapshots the last completed window::View and emits Modify
on change; bars read current, never the effectful view cell. View.status
holds the originating Plugin's transient word or search count. With a
notification region, ordinary messages use its stream instead; command
output such as a history listing still uses the existing output path.
The drawer drains wire events before any Plugin reads its subscriptions.
Local-only subscribers use that merged cache; a subscriber with a remote
watch may drain the wire itself. Local events produced during the frame
are merged before chrome reads, keeping text and revision in one frame.
A frame over a server resource that performed wire traffic drains again
for its own remote effects; local drafts announce their changes locally.

Use the window's existing `window::View.over` for its active draft and
`cursor` for its position. Name resolution follows source Info.name,
ask target Info.name, basename of ask.name, then `[No Name]`. A draft's
`history.tree` supplies head and published; `[+]` means they differ.
Pending local edits use the draft's predicted head, not the server's.
Read-only drafts have no History and show `[readonly]` in place of `rN`;
they are never modified drafts.
Statusline text retains `name  line:column  rN[+]` and the existing
mode, recording, showcmd, progress and search-count words. Hosts without
a notification region retain the transient-message fallback.

The bufferline enumerates `/self/dev/buffers` in listing order. Labels include
source-backed drafts, or source-less drafts when active or modified (History
head differs from published). Mark View.over active; keep no duplicate list.
A source-less inactive name is `[No Name]`; only the active ask supplies an
intended absent filename. Source-less drafts expose an encoded-Rd owner cell,
initially NONE, write-once to a Plugin-owned Rd; further writes are Busy.
Owner unload closes the draft. Drafts over read-only local Plugin sources
also expose this cell and require an owner from the source's Plugin.
Non-NONE owners identify drafts excluded from the list and Buffer cycling,
including disposable transcripts, command output and bar text. Other
source-backed drafts have no owner cell; owned drafts cannot acquire a saved
source.

## Progress

The search source points to `/self/search/<n>`, whose `progress` child
serves the sdk's existing `Progress { done, total }`. Discover/read the
cell by its declared progress api and watch Modify and removal. Never
read matches to advance work from a bar. Re-resolve after a pointer
change, removal or event gap; no polling scan or Plugin tick is needed.

The operation container is the progress cell's grandparent, `search`
here. Producers name that container by a verb stem. Upper-case its
name and append `ING`: `SEARCHING`. For a known unfinished total,
show `done * 100000 / total` as a percentage with three decimal
places, using widened integer arithmetic. For total 0 show the done
count and omit ETA. Hide completed known-total progress. Missing
progress or NONE displays nothing.

Use sdk `progress::eta` with the progress rd's own Info timestamps,
rounding remaining nanoseconds up to seconds: `SEARCHING 12.329% ~3s`.
No statusline clock is read. The sdk owns arithmetic and the producer
owns timestamps; progress carries no presentation fields.

## Region attachment

`/self/dev/regions` offers `regions`. `attach(Attachment { role, view })`
returns `/self/dev/regions/<role>`, whose `ask`, `size`, `view` and
`input/keyboard` are bound by the host. The supplied View is a normal `window::View`,
with text served by its `over` rd. The closed roles are `bufferline`,
`statusline`, `minibuffer`, `notification`, `picker` and `whichkey`. Invalid
roles/views fail Invalid; an occupied role fails Busy. Reattaching the
same View updates its role. Plugin unload removes its attachments.
Attach validates before changing any binding.

The single top row is the default tabline unless a loaded bufferline replaces
it with Buffer labels and tab indicators. The Client's READ/WRITE decimal
`/self/dev/display/0/options/showtabline` accepts 0/1/2: hidden, multiple tabs
(default), always. Vim `:set showtabline` reads/writes that same cell.
A bufferline keeps its current visible default; its READ/WRITE boolean
`/self/bufferline/options/always_show_bufferline` defaults true. False hides
it with at most one listed user Buffer; Plugin-owned drafts are unlisted.
Below it: editing windows, statusline, then an open minibuffer or picker;
passive which-key follows when neither is open. Notifications use the status
area. The picker has a query and at most eight candidate rows. Tiny displays
preserve an editing row and focused query before passive bars.
The tui sizes and clips all rows and tells each region its own size.
Inactive auxiliary regions consume no rows. No Plugin holds
terminal coordinates or assumes the editing window's old size.

`focus(view)` requests an attached minibuffer or picker while its session
is open. Another focused session refuses Busy; NONE returns to its
originating editing window. Invalid targets
are refused without changing focus. The host retains that window's
identity throughout, dispatches keyboard input only to the focused
region, and restores focus when the session or its owner disappears.

An editing-window open/back request begins an input handoff. Keys typed
before it completes belong to the arriving Plugin, including a chain of
queued switches. Only handles opened during its start inherit the request
boundary; independent observers open at the current end. A failed switch
restores those keys to the prior window.

The main keyboard stream remains the typed ingress while a minibuffer
is focused. Its host queues and records each complete resolver::Input
before calling regions.route; routing is per input, not selected when
bytes are written. Route forwards the Input to the focused minibuffer
View's resolver::resolve (which returns Nothing) and returns true, or
returns false when unfocused. Only unconsumed inputs enter the main
resolver. Typed, fed and released inputs share this path and its budgets;
Press, origin and released remain intact. Minibuffer reads no second
keyboard stream. Hosts with no minibuffer need no route calls.
Before delivery, route reads the minibuffer's rendering-only View so it
can release a disappeared owner's session, then rechecks focus. That
input remains unconsumed if focus returned to the editing window.

## Minibuffer handover

`/self/minibuffer/line` offers `minibuffer.open` over
`Open { owner, prompt, history, text }`.
The Plugin home stays a container; line is its callable child.
The owner offers `prompt.changed(text)`, `submit(text)`, `cancel()` and
`complete(text) -> Completion { text, from, candidates, form }`.
The line is bounded by the existing Command limit (4096 UTF-8 bytes);
the prompt label and history namespace are at most 64 bytes each.
Histories belong to namespaces, not owner Rds or display labels: Vim
names `command` for `:` and `search` for both `/` and `?`, retaining
history across Buffer stays. The owner validates operation
limits, including search's 1024-byte pattern, through existing doors.
A second simultaneous open is Busy; invalid owners/text change nothing.

The minibuffer holds `reovim_client_sh::Line`, histories and the menu.
Completion comes from the owner: `text` is its normalized base line and
`from` is a UTF-8 byte boundary in that line. Normalization also applies
with no candidates. Candidates replace its token, as sh::Completion
specifies, and `form` is one candidate's usage text or empty. This keeps
style-specific option names and Ex abbreviation policy at the owner,
which reuses sh::complete for declared names/flags and paths. The
owner's existing env supplies PATH/cwd; Open carries no copy. Completion
is READ and changes no session state; invalid offsets are refused.
It takes focus while open and sends the entire line after edits for
preview. The owner retains operator/count, prior mode and saved origin.
A rejected edit leaves the session open. Submit or cancel ends it once,
returns focus, and reports callback failure. Owner removal also cancels.
Release mutable Plugin state before calling another Driver.
Owner callbacks return their outcome to the host's existing queue;
Command/Fipe execution starts after routing returns, preserving call
depth bounds and the ordinary execution path.

For `:`, the owner prepares the existing `resolver::Command { line }`
and runs the whole line through the shell with style names first on
PATH. For `/` or `?`, it keeps one search view per stay and uses the
existing `search::seek`, restores the saved origin on cancel, and
commits the requested motion on submit. Preview/cancellation,
operator searches and visual/count prefixes remain the owner's policy.
No Vim state or search implementation is copied into the minibuffer.

Recording moves with the line to host input dispatch, before focus
routing. Preserve the complete Press, origin and released flags;
record typed keys once, never replayed/released keys again. Macro and
repeat input follows the same focus path, budgets and revision rules.

## Messages and notifications

A Plugin may serve a bounded `/self/<plugin>/messages` READ stream,
offering `messages`. First sequence is 1. Reads are sequence-addressed complete concatenated
`Message { seq, level, text }` records, without a sequence prefix.
Sequences increase monotonically; Modify means appended entries.
Caught-up reads are empty. Too-small reads fail Invalid without
consuming an entry. Old entries may be trimmed; a first sequence past
the reader's cursor exposes a gap, using the log's existing rule.
Levels are sdk::log::LEVELS (0..7); source Info supplies identity.
The shared Plugin stream keeps 128 entries of at most 4096 UTF-8 bytes;
longer notices end with ` [truncated]`. Repeated text remains distinct.
Vim publishes the current generation after each input; internal command
result copies are not additional notices. CLI output and REPL diagnostics
and restart notices use the same declared stream.

Notifications watch `/sys/log` and discovered Plugin homes/streams for
changes, deduplicating by source and sequence. Batches follow their last
observed source event, so the latest append wins across streams. Container-only
export
namespaces are enumerated; only READ namespaces are watched. Local catalog
events discover new children. Only log levels 0..4
(warn and worse) are admitted; every declared Plugin message is admitted
with its truthful severity (normal 6, warning 4, error 3). Sequence gaps
produce explicit warning entries. Removed sources retain their history.
Malformed Plugin batches produce an error notice and retry on Modify.
Each arrival replaces the visible notification for three seconds on the
Host clock. `/self/dev/clock` is READ encoded u64 monotonic nanoseconds,
independent of Kernel log timestamps. The notification View declares
`notification.deadline() -> u64` READ; 0 means no expiry. Declarations
are supplied before attachment; the bound notification View forwards
only this declared READ api. Window/display records remain unchanged.

The tui caches the deadline and waits at most its normal poll interval,
shortened to that deadline. Expiry reads the View once using local state
and clock only: no source read, Since, wire message or provider tick.
Real merged events independently refresh sources. Simultaneous expiry
and arrival refresh after fading, so the new entry is retained and shown.
No notification View/source reads occur on an idle step before expiry.

A notification occupies the bottom status row until fade. Pending input
from context.pending stays visible at its right edge, clipping the notice
as needed; this does not change the notice, its expiry or history. The
statusline returns after fade; a focused minibuffer remains below it.
Editing height and cursor do not shift. Tiny heights prioritize editing
and the focused prompt; omitted notices remain in history. A dedicated
message row would be a deliberate later layout change.

`/self/notifications/history` is bounded plain text: 256 entries and
64 KiB total, each at most 4096 bytes. Exhausting either bound evicts
oldest entries. Fade changes visibility, not history. Vim's `:messages`
(or `:mes`) reads that cell through the existing Command output path,
like `:buffers`; its listing is not appended as another notification.
The command returns the full history; its View word retains the existing
4096-byte display bound. Typed multi-line listings appear only in their
output window. Multi-line errors also enter history at error severity.
A binding's counted first line and remaining output form one entry.

## Compatibility and evidence

Window/display ABI and bottom-row text stay unchanged. Tabline/bufferline
share one physical top row; source-coordinate comparisons account for its
visibility. Hosts without passive bars retain the fallback status row;
minibuffer/notification alone does not disable it. Provider tests cover
snapshot repaint, cleanup, switching and tiny heights. Notification fades
require their provider; input-to-frame claims require retained samples.

[Picker/keymap](picker.md), [view options/rows](view-options.md) and
[theme data](theme.md) own their Experimental contracts and boundaries.
