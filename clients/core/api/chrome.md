# Chrome contracts

Status: Experimental. The Client provides attached regions and context;
statusline, bufferline and minibuffer Plugins use them. Notification
presentation remains a declaration. The owning wire types are
in [chrome.rs](src/chrome.rs); existing window, display, resolver and
Buffer declarations remain in [lib.rs](src/lib.rs).

## Terms and ownership

An editing window is the main region whose `ask` and `view` identify
what is being edited. A chrome region is an attached Plugin View beside
it. An owner is the originating host's callback rd for a minibuffer
session. NONE means no rd, as defined by the existing Client api.

Plugins own bar text, line editing and notification policy. The host
owns region bindings, input dispatch and focus. The tui owns geometry,
clipping and painting. No Kernel change, split or float is required.
The declarations do not add a second shell, search or line editor.

## Facts the bars read

Each editing window has a READ `context` cell, encoded as
`regions::Context { mode, pending, recording, search }`. These are
source Rds, NONE if unsupported. A mode source is UTF-8 mode text;
pending is showcmd text; recording is a register name or empty; search
is an encoded Rd of a search whose fill is in progress, or NONE.
It names the search when filling starts and becomes NONE on completion,
cancellation or replacement. Each change emits Modify. A Plugin may keep
a separate held-view source for highlighting after cancellation.
Bindings changing
emit Modify on context; values changing emit Modify on their source.
The host binds these sources from the current Plugin's optional children
named mode, pending, recording and searching. Bars read these facts without
a concrete resolver type or Plugin name. The plain READ `current` cell
beside context snapshots the last completed window::View and emits Modify
on change; bars read current, never the effectful view cell. View.status
holds only the originating Plugin's transient message, prompt or count.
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
Statusline text retains `name  line:column  rN[+]` and the existing
mode, recording, prompt/message and search-count words at cutover.

The bufferline enumerates `/self/dev/buffers` in listing order. Include
a draft with a source, or a source-less draft when active or modified
(head differs from published). Mark View.over as active. No duplicate
list is maintained. A source-less inactive name is `[No Name]`; only
the active ask currently supplies an intended absent filename.
Source-less drafts expose an encoded-Rd owner cell, initially NONE.
It is write-once to a Plugin-owned Rd; subsequent writes are Busy.
Owner unload closes the draft. Non-NONE owners identify disposable
transcripts and bar text, which the bufferline excludes. Source-backed
drafts have no owner cell; owned drafts cannot acquire a saved source.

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
with text served by its `over` rd. The four closed roles are
`bufferline`, `statusline`, `minibuffer` and `notification`. Invalid
roles/views fail Invalid; an occupied role fails Busy. Reattaching the
same View updates its role. Plugin unload removes its attachments.
Attach validates before changing any binding.

Order: bufferline, editing window, statusline, then an open minibuffer;
notifications occupy the bottom auxiliary area. In tiny displays,
preserve an editing row and the focused minibuffer before passive bars.
The tui sizes and clips all rows and tells each region its own size.
An inactive minibuffer/notification consumes no rows. No Plugin holds
terminal coordinates or assumes the editing window's old size.

`focus(view)` requests the attached minibuffer while its session is
open; NONE returns to its originating editing window. Invalid targets
are refused without changing focus. The host retains that window's
identity throughout, dispatches keyboard input only to the focused
region, and restores focus when the session or its owner disappears.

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
offering `messages`. Reads are sequence-addressed complete concatenated
`Message { seq, level, text }` records, without a sequence prefix.
Sequences increase monotonically; Modify means appended entries.
Caught-up reads are empty. Too-small reads fail Invalid without
consuming an entry. Old entries may be trimmed; a first sequence past
the reader's cursor exposes a gap, using the log's existing rule.
Levels are sdk::log::LEVELS (0..7); source Info supplies identity.

Notifications watch `/sys/log` and Plugin messages, deduplicate by
source and sequence, and show warn and worse (0..4). Each arrival
replaces the visible notification for three seconds on the Host clock.
The Plugin owns bounded history, retained after fade/source removal;
expiry changes visibility, not history. The tui schedules expiry redraw
without ticking the source Plugin. History bounds are finite and owned
by the notification provider; exhausting them evicts oldest entries.

## Compatibility and evidence

Window/display ABI and bottom-row text stay unchanged. The bufferline
adds one physical top row; parity and smoke compare source coordinates
with that offset accounted for. The real app attaches both Plugins;
hosts with neither passive bar retain the existing fallback row;
minibuffer/notification alone does not disable it. Provider tests cover
snapshot-only repaint, owner cleanup, switching and tiny heights.
Notification fades require their provider; input-to-frame claims require
retained latency samples.
