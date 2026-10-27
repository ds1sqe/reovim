# Safe owned checkout

`repository.checkout(branch)` accepts an exact full local or remote-tracking
reference from the [branch catalog](queries.md), never an option or arbitrary
revspec. Preparation resolves its commit tip and revalidates that identity
before native mutation; a missing or moved target is Stale. Local checkout
attaches HEAD; a remote-tracking selection detaches at the prepared tip and
never creates a local branch. No forced checkout is used.

The hosted selector rejects the low-level local names HEAD, @ and - as
Unsupported before mutation: Git interprets those short forms as revision
operators. Other leading-dash names remain literal through --end-of-options.
The provider preserves the full raw reference throughout selection.

## Acceptance and lifetime

Composition injects the separate [checkout table](src/checkout.rs). It
validates the authorized worktree/gitdir using the index adapter's existing
containment and linked-tree back-reference checks. Preparation is bounded,
cancellable and has native deadlines. Prepared means the captured identity
and candidate paths are ready; commit accepts ownership of the mutation.

After acceptance, the native checkout outlives result/observer close. It has
no automatic deadline and continues draining until Git exits, even when a
retained stream fills. A hung accepted checkout remains Pending and occupies
one of four mutation workers shared with index staging; it is never killed
merely because an observer closed, time elapsed or output exceeded a bound.
Pre-cut failures perform no checkout. Native Git owns index.lock contention;
Busy never removes another writer's lock. Git's ordinary hooks remain active.

`State.kind=9`, Buffer/revision are zero. Its usual result/reader lifecycle
follows the [Git contract](../README.md). Normal success has empty error;
completion stderr may appear in detail. The result root retains stdout.
Each retains at most 4096/65536 bytes respectively. If either overflowed,
State.truncated is true and root text labels the retained data as a truncated
prefix. This bounds retention without interrupting accepted native work.

## Refusal paths and truthful failure

A native dirty/untracked refusal reports WouldOverwrite with Git's stderr
verbatim within the diagnostic bound, preserving files, HEAD and staged
entries. blocked(Page) returns sorted unique raw affected paths even though
the job failed. A wrong kind/error is Invalid; pending checkout is Busy.

Git prints control bytes in refusal paths without framing. The adapter
captures NUL-framed dirty/untracked candidates before checkout and checks
that set again after refusal. It reconstructs only one complete known-path
partition of the diagnostic. Ambiguous or unprovable framing makes blocked
Unsupported while State stays WouldOverwrite and retains the native message.
It never splits stderr lines into invented paths. Candidate admission bounds
are 4096 unique names/prefixes and 64 KiB total bytes; refusal reconstruction
has at most 4096 diagnostic bytes and fixed bounded dynamic-program state.

Other native failures retain their cause where known. An unknown outcome
after native execution began is Indeterminate, never a claim of rollback.
The Client reports/requeries actual repository state and does not retry a
possibly completed checkout automatically. Truncated diagnostics remain
explicit even when the native operation succeeded.

## Source refresh

Checkout changes files through Git. The Client Git service triggers ordinary
[Text source refresh](../../text/api/refresh.md) and
[Client draft refresh](../../../clients/core/api/refresh.md), one draft at a
time. Clean drafts adopt a changed source through one undoable published
History child. Unsaved or moved drafts retain their accepted content and are
flagged externally changed; deleted/unreadable sources also preserve content.
Unchanged sources are compared first and do not flag unrelated dirty drafts.
There is no implicit save, draft flush, History reset or new file watcher.
