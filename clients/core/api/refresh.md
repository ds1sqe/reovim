# Draft source refresh

`client.draft.refresh(expected)` admits a READ job without flushing pending
edits. `expected` is the nonzero visible draft generation; zero is `Invalid`
and a different generation is `Stale`. The draft must be an eager editable
Text Buffer exposing [source refresh](../../../modules/text/api/refresh.md).
Scratch drafts, read-only presentations and other providers refuse rather
than invent source or overwrite semantics.

Keep a READ handle and read the encoded `draft.Refresh` status to service
bounded work. Each poll performs one Text job poll or captures at most 16 KiB
of the resulting Buffer. At most 64 jobs and 64 MiB of temporary candidate
bytes are retained per Client. Pressure refuses `NoSpace`. Closing the last
reader cancels unfinished Client work and releases the Text observer; any
already installed Text History child remains. Closing the draft cancels its
jobs. A completed job is immutable and announces Modify.

An unchanged source leaves pending edits intact and editable. A changed
source reloads only a clean idle draft whose visible generation and cached
History still match the captured values. Capture and installation also fence
the server Buffer head. A clean draft can adopt a refresh installed by
another Client; it does not assume its own Text job created the new head.

Dirty or concurrently edited drafts keep their accepted bytes. If their
source or server head changed, they are flagged externally changed and stale;
subsequent sync, save and edits refuse `Stale` through the existing conflict
path. A missing, unreadable or oversized source reports the failure without
flagging the draft stale. Unsupported providers are left alone.
`external` reports this
unresolved state, which explicit `draft.reload` clears. An error is a Kernel
Error name, empty on success; `generation` is the retained visible generation.
An unchanged-source result whose draft moved is discarded as `Stale` without
flagging a source conflict.

Refresh never saves or resets History. Clients own conflict presentation;
Text owns source capture and the one undoable published History child.
Checkout is the first trigger; this declaration introduces no file watcher.

## File commands

`outside.changed` delegates to Text's guarded source version. A clean draft
uses `draft.refresh` to adopt the result. A modified draft keeps its edits
and history when a version check finds an outside change.

`outside.discard` starts an explicit forced refresh for an acknowledged
draft. An unsettled flush refuses Busy. The draft supplies its cached head,
publication and source to Text. A dirty revision already present when the
Client acquired the draft belongs to another editor and is protected until
publication changes. A forced refresh restores this revision when present.

`outside.known` tells what a draft holds without asking the Buffer: its
head and publication, whether edits are still waiting, and the unsaved
revision that its own edits are on. `Seen.head` names a revision that the
person has been shown; it counts only while it is below the head.

`outside.take` reloads a draft onto the head of another Client. If that
head is unsaved, a later `abandon` of the draft returns to it. A plain
`draft.reload` does not promise that, as it also follows a person's own
edits made through a view of the same Buffer.

`outside.moved(cursor)` tells whether the Buffer of a draft has changed
since `cursor`, from the events that have already been polled: it sends
nothing. A cursor of 0 starts the watch and answers that it moved, so the
caller compares the two once. The answer has the next cursor. A Client's
own flush moves the Buffer too.

`outside.abandon` restores the shared head before retiring the draft.
If another Client changed the head or publication, the shared history is
left alone. Only a closing draft can be released without adopting the new
head locally.

For a mounted view, call `outside.abandon_view` on the original draft.
The Client verifies the mounted draft's view, original Buffer and file
captured at mount. The mounted draft supplies the acknowledged head,
publication and inherited revision. Text checks these against the live
Buffer before restoring the source through history.

`outside.overwrite(over)` prepares an explicit forced save of a stale eager
file draft. It returns false for an ordinary draft. It rejects an unsettled
command, delivery or save with Busy and unsupported views with Unsupported.
The Client checks the source and captures the live History and image before
replacing the failed edit log with one replacement against that head.
With `fix_eol`, a nonempty draft missing its final LF gains that byte in
the same replacement. The caller still starts a normal save.
A shared text past `head`, the one the caller knows of, is Stale, and a
further head change can refuse the replacement too.

`outside.finish_line(at)` appends a missing LF at the end of nonempty
text for an ordinary write. If the flush returns Stale and this LF was
the only change to an idle draft, the Client retires it. The draft is
behind and has no local replacement to offer.

`outside.can_overwrite` checks eligibility without staging. Its live UTF-8
check is current through the last event poll. Overwrite always reads
the live image again. A draft without a failed change returns false.
Both methods refuse invalid UTF-8 in
either image with Invalid and a draft beyond the 15 MiB pending limit
before newline completion with NoSpace. A Client may copy the eager draft
under another name independently of publication. Mounted and paged views
need revision-checked reads of the underlying Buffer's bytes.
