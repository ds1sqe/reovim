# External source refresh

`text.refresh/1` belongs to a Text Buffer with a source. Its `start` method
requires WRITE authority and a nonzero `expected` History head. Zero is
`Invalid`, a different head is `Stale`. It admits a job without reading the
source or flushing a Client draft. A Buffer without a source is `Invalid`.

Retain a READ handle on the returned job Resource. Reading it advances at
most one source lease operation or 16 KiB read and returns encoded `Status`.
`done=false` means pending. Completion publishes Modify and fixes the
answer; empty `error` means success, otherwise a Kernel Error name.
Closing the last job reader cancels before installation and releases its
source lease and temporary storage. A completed installation survives close.
There are at most 64 refresh jobs. Temporary and installed bytes share the
Text owner's retained-data budget; exhaustion is `NoSpace`. Old History
states make way for the installation, not for the job: one that is refused,
fails or is closed before it drops none.

The source must provide the SDK [source lease](../../../sdk/rust/src/source.rs)
so refresh holds one captured identity and length. Unsupported source shapes
refuse `Unsupported`. Lease validation detects in-place modification;
replacement of a pathname preserves the leased identity. Refresh is a
snapshot, not a filesystem watch or a promise against future external writes.
The current eager Text History admits refresh; lazy byte Histories refuse
`Unsupported` rather than materializing an unbounded source.

Compare source bytes with the last published History state before deciding
whether it changed. An unchanged source succeeds with `changed=false` even
when the Buffer contains unsaved changes. Revalidate the captured head and
published revision before installation. Concurrent edits or publication are
`Stale`, preserving all accepted content. A changed source with an unsaved
Buffer also refuses `Stale`; it never replaces those edits.

A changed clean source becomes one History child labelled `refresh`, which
is also the new published revision. Undo can restore the previous bytes;
History is never reset. Successful `revision` identifies the installed or
unchanged head. `changed=true` means the source differed, including a dirty
refusal; callers inspect `error` before claiming installation. A missing or
unreadable source retains the Buffer and reports its real source error.

Client refresh owns local pending edits and presentation. A Client may reload
a clean unchanged draft from the successful Buffer result; a dirty or moved
draft keeps its bytes and is flagged as externally changed. No caller uses
refresh as an implicit save or a private replacement of Buffer bytes.

## Explicit discard

`recovery.changed` checks the version retained for write admission. The fs
provider compares identity, kind, length and modification time for present
files. An unchanged version still needs read access. Report Gone or Denied
when access fails. Recheck the
observed stamp across lease acquisition. A later replacement leaves that
lease and its original stamp together.

`recovery.reload` takes the source Resource, expected head and published
revision. It admits the same job under all three guards. Recheck them before
installation. An explicitly discarded dirty head receives a published
child even when the file still contains the published bytes. Undo can
recover the previous head.

A partially resident Buffer admits `recovery.reload` too. It takes a new
lease of the source instead of a copy. The edits before it are made of the
old bytes and go with them: the installed revision is the root of a new
tree, Undo stops there and `goto` an older revision is Invalid.

`recovery.restore` moves to a retained revision under the same three guards
without reading or writing the file. The target is the publication, or a
revision inherited from another Client. A moved guard refuses Stale before
any change. The restore uses the same History as Undo.
Redo stops at the abandoned branch. Explicit History references stay valid.
