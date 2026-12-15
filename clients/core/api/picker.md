# Picker and keymap contracts

Status: Experimental. `plugins/picker` and `plugins/whichkey` provide
the picker and passive continuation hints. Rust owners use the picker declarations directly;
Fipe registration awaits a Fipe-level consumer (render/import tests remain).
Attachment/focus behavior is in
[chrome](chrome.md). Wire shapes are in [chrome.rs](src/chrome.rs);
execution metadata is in [lib.rs](src/lib.rs).

## Terms and ownership

A candidate has a stable opaque id, display text and documentation. A source
is an immediate child listing or an owner's normalized method-output
snapshot. The owner retains the operation and the association between an
id and its original value. The picker owns query editing, matching and
selection. The Client owns focus and the drawer owns geometry.

The `picker` role is focusable; `whichkey` is passive and never requests focus.
Picker uses
`sh::Line`, with its own query, rather than replacing the existing
minibuffer's owner or adding selection keys to every prompt callback.
Context.keymap and Context.options are optional source Rds; NONE means no
supporting provider. They are not copied keymap/option values. The extended
Context is part of regions version 2; all consumers rebuild together.

## Sources and session

`/self/picker/open` offers `picker` WRITE methods:

- children(Open { owner, source, prompt }): snapshot immediate children in
  listing order, with id = child Rd.0 and Info supplying text.
- items(Items { owner, prompt, items }): normalized Item { id, text, doc }
  snapshot from any declared method's Sequence output. The owner invokes
  that method with its actual rights/input and validates its type first.

Picker/3 returns a provider-global increasing epoch from children, items
and start(Start { owner, prompt, live }). Static sessions keep local ranking;
query edits do not restart their query-independent producer. Live query
edits allocate a fresh epoch and queue pick_owner/2.query({epoch,text}).
Callbacks only queue work; source I/O never runs in query editing or paint.

append(Batch { owner, epoch, items, done, status }) preserves query/selection.
replace({owner,epoch,items,done,valid,status}) atomically accepts a live query;
valid=false retains the last valid rows with selection disabled. Empty live
queries immediately clear rows. Older batches, previews, cancellation and
actions are dropped, including after close/reopen. Future epochs are Invalid.
Owners retain the returned/current epoch for all producer calls and callbacks.
Cancellation takes {owner,epoch}; it cannot close a newer session.

Status is a 256-byte presentation word supplied by the owner, including its
found count, progress or errors; Chrome does not infer source semantics.
A batch is at most 2,048 Items. Identity/aggregate refusal discards the stream,
restores focus and reports it. Owners preflight bounds and cancel after
transport/type failures. No completed source silently truncates results.

Vim appends one file page after queued inputs per main frame, with a 20 ms
minimum delay between batches so geometry rereads cannot stack work.
Cancellation, choice and owner loss drop the job; no server cursor remains.

Items also accepts normalized owned output cells such as exec.metadata.
The owner closes those cells after decoding. Picker never accepts arbitrary
method names or interprets a doc as code. Live owners decide how to reuse
their producer across queued query epochs.
Buffer sources use chrome.md's eligibility rule. Vim's `/self/vim/pick`
offers `pick_owner` and READ `pick_source.files(Files { root, from, first })`
returning a Page of at most 2,048 Items and an opaque continuation.
The owner uses the [filesystem scan](../../../modules/fs/api/src/lib.rs):
server-side relative path pages with no Resource registration per file.
The server owns ignore policy, bounds and metadata-validated caches; see
that contract for nested `.gitignore`/`.ignore`, hidden paths and exclusions.
A page may be empty while its opaque continuation advances. No open handles
or per-client server cursors are retained. Selection uses ordinary path
lookup; the walk remains a non-atomic filesystem snapshot.
`pick files`, `pick buffers` and `pick commands` open the three snapshots.
With the provider present, defaults bind `<Leader>ff`, `<Leader>fb` and
`M-x` respectively; user init runs afterwards and can override them.
Hosts without it retain the CLI binding. Buffer choices retain the exact
draft identity, including a modified source-less draft and intended name.

`sg`, `pick grep` and `<Leader>/` open a live directory Search over cwd.
The owner coalesces query callbacks and seeks the retained Search view;
empty and refused queries close its old work. Invalid patterns preserve
Chrome's last rows with selection disabled. Directory progress supplies
found/file counts, skipped/failed counts and ETA; unknown totals show `?`.
The owner keeps source identities and byte coordinates, locates line and
byte column in sequential 64 KiB lease windows, and reads at most 4 KiB
for a selected preview. Selecting revalidates the source and uses its
identity with the ordinary locator/open path. Display paths are labels.
The candidate bound ends work explicitly with NoSpace; refine the query.

The native composition calls `Editor::pick_tick` outside input and paint.
It admits ready input first and advances at most one bounded producer turn
after a painted key frame when measured cost fits the remaining budget.
Idle turns also advance work. Physical I/O can still block this base;
held-read qualification requires Parallel Fs and a nonblocking Carrier.

Children sources watch membership/names/removal; Overflow rebuilds the
snapshot. The owner revalidates a chosen identity before opening it.
Identical labels may have different ids; duplicate ids are Invalid.

Bounds: 16,384 entries, 16 MiB total encoded candidate data, 1024 UTF-8
bytes per label, 4096 per doc, prompt 64, query 256. Reject excess with
NoSpace before opening/changing a session; never silently truncate.
Owners preflight normalized snapshots against these limits. Malformed
values outside declared wire types are Invalid before a provider call.
Bounded work does not prove the 16 ms input-to-frame budget. A 10k-entry
source must be measured with the implementation and raw samples retained.

Validate owner/source before focus. A second session is Busy. The owner
offers pick_owner/2 choose({epoch,id}) and cancel(epoch), both WRITE. Enter chooses;
Esc cancels; Up/Down or C-p/C-n changes selection. The Plugin requests at
most eight candidate rows plus one query row; the drawer clips, preserving
an editing row and the focused query before passive bars at tiny heights.
Live selection changes queue owner.preview({epoch,id}). The owner opens
preview data by its retained identity/coordinates in a later turn, then
publishes picker.preview({owner,epoch,id,text}). Text is at most 4,096 bytes;
wrong-selection/old-epoch replies are dropped. At most three preview rows
share the existing nine-row panel, with source control bytes escaped.
Live rows stay in producer order; static ranking below is unchanged.

Callbacks run once after input routing through the host's existing queue.
Release mutable state before crossing Drivers. Owner/source removal cancels,
closes watches and returns focus to the originating editing window. Failed
callbacks preserve their error through the ordinary messages path.

## Matching

Picker uses a greedy leftmost scalar subsequence, ASCII case-insensitive,
with non-ASCII scalars matching exactly. There is no normalization or locale
dependency.
Skipped scalars are between the first and last match, excluding matches.
Rank by fewer skipped scalars, earlier match start, shorter label, then
original source order. An empty query retains source order. Cache source
labels outside query endpoints and draw only the visible candidate rows.

## Keymap and which-key

Keymap v2 keeps its READ replay-script bytes and offers
`keymap.current() -> Hints` READ. The resolver filters its actual held keys
using the same Leader expansion and ordering as ordinary binding lookup.
Hints { prefix, since, bindings } carries display text, Host monotonic
nanoseconds and Binding { keys, line, doc, enabled } entries. A heading
may truncate at 4096 UTF-8 bytes. An empty prefix with bindings shows the
current keys on demand. Window mode and on-demand hints have since=0.
Modify announces changes to the prefix, bindings, Leader and visibility.
Disabled keys appear dim. Groups name the next key and have no command.

Keys show the next key or the full exact match (64 bytes). Line is at most 4096 and
doc at most 256. The map keeps at most 4096 bindings and 4 MiB encoded data;
overflow preserves the previous map. Docs are the optional third argument
to the existing bind command, default empty. Quoted command text opts into
the optional third argument in `bind KEYS "LINE" "DOC"`. Unquoted text takes
the entire rest of its line, including pipes and spaces. Replay quotes
command and doc only when a description exists.
An empty doc uses the simple command's metadata first line, then the bound
line. The Experimental bound command v3 adds a final conditions string of
whitespace-separated pairs. Scripts put each pair before the keys, as in
`bind -in window.kind=directory q "quit" "Close the listing"`.

`bind -group <Leader>n "notes"` names a prefix in the hints. It uses
the same record with keys set to `-group`, line to the prefix, doc to
the quoted name and conditions empty. A name takes one map entry, follows
Leader and creates no action. Use `""` to clear it. A short binding keeps
its own description. The keymap script includes the group lines.

Every `-in NAME=VALUE` must match. A repeated name or malformed pair gives
E474. An unserved name never matches and produces one warning per session.
The read-only `/self/dev/windows/N/kind` forwards the owner's kind when it
provides one. Vim serves text, directory, output and repl. The picker takes
input separately. The focused window supplies `window.kind` at resolution,
including the shortcuts offered by the command picker and hints.

More pairs win, then the later line. Matching keys and the same pairs in
any order replace a binding, or remove it for an empty line. Replay keeps
the pairs in written order and omits removed defaults. A recording's stop
key takes priority over a new binding.

Which-key reads Context.keymap through this declaration, never parses the
replay script or names a concrete editing Plugin. It shows continuations
after 200 ms of the current held prefix, using the Host clock in chrome.md.
Immediate hints stay until the mode ends or the next input after `g?`.
The drawer fills columns down then across above the status row. Its region
size gives the available width and a budget of one third of the screen,
leaving at least one editing row. Its float uses only the rows it fills.
On overflow active keys come first and the last slot counts hidden keys.
A changed prefix restarts the delay. Clearing it or losing its owner hides
the hints immediately. The exact binding appears first so it stays visible
when continuations fill the drawer.

The which-key View declares `whichkey.deadline() -> u64` READ, 0 meaning none.
The drawer caches it, shortens its normal poll wait and reads the View when
due. Modify events independently refresh the hints. The role forwards only
this READ API. The drawer uses the cached deadline between events.

Vim owns binding resolution. When typed keys match a complete binding and
also begin a longer one, Vim waits up to `timeoutlen` milliseconds (default
1000). A continuation that arrives before the deadline extends the sequence.
At zero, Vim decodes continuations already queued in the same read.
A mismatch, pointer input, focus handover or expiry runs the shorter binding
in its original window and mode first. The next key can start a new mapping.
Pointer input and focus handover discard a pure prefix in its original
window. A pure prefix or unfinished macro has no timeout.
Vim checks expiry on its existing active editor turn.

## Commands and explorer

M-x uses exec.metadata for the originating command surface, including its
Vim/static/exported declarations, cwd/PATH/import scope. Map name/doc/form
to candidates and retain ids locally. Required-argument commands open the
existing minibuffer with name plus a space; no-argument commands enqueue
the name through the normal Command path. Ex abbreviations remain Vim's
policy. The default M-x opens the picker when its provider is present;
cli remains
an explicit command. No new command discovery service is needed.

Explorer `a` asks the shared minibuffer for one name. Submit calls the
current directory's declared fs.create under WRITE; a trailing slash uses
fs.mkdir after removing it. Empty input cancels. Internal slash, dot,
dotdot and NUL are Invalid; existing names are Stale; missing rights remain
Denied. Never fall back to overwrite. Success selects/refills using the
returned Rd and events; Enter retains the existing ask path. No new fs API
or native I/O in the Plugin is needed.

## Evidence boundary

Declaration/type/render tests prove record transport and method rights.
Runtime implementations must exercise focus, removal, callback failures,
source gaps/limits, repeated labels, prefix timing and the 10k-entry input
budget through public providers. See [view options](view-options.md) and
[theme data](theme.md) for the remaining presentation contracts.
