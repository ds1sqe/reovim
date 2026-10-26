# Git Module contract

The Experimental [declarations](api/src/lib.rs) have a `no_std + alloc`
provider for status, diff, hunks, stage and reset. Other declared queries
and mutations return `Unsupported`. Git runs only through the separately granted Interface
Process table; this package introduces no native subprocess or repository
reader.
Plugins depend on these declarations and Resource paths, never a concrete
provider. Client presentation, key bindings and picker actions stay outside
this Module. There is no stash or whole-file staging API here.

## Repository and work Resources

`/module/git/open` implements `git_open/1`. Its `root` is an authorized
directory Rd. Work discovers its enclosing worktree, including linked trees,
within the FS grant. Bare repositories and discovery above that grant refuse.
Directory aliases share a native lease keyed by discovered worktree root.
The returned `/module/git/<repo>` has READ, WRITE and CONTAINER rights and
`repository/1`. Open validates Resource shape/authority; repository discovery
and Git failures are reported by work results. A repository cannot be
retargeted. `open` itself never performs a repository walk or waits on Git.

The consumer opens and retains a READ handle on the repository as its lease.
Each query returns a distinct result Rd immediately, never a long Pending
reply. Results have READ and CONTAINER rights and `result/1`; each has a
`progress` READ child containing the existing SDK
[Progress](../../sdk/rust/src/progress.rs), plus a `state` READ child encoding
`State`. The result root reads a human-readable state; paths and diagnostics
escape control and non-UTF-8 bytes. Typed callers use `state()`.

Consumers retain a READ handle on each result. Work begins on the first
reader; a returned but unopened Rd holds no running job. Each result retains
its repository lease and, for file work, its source Buffer lease. The last
result reader cancels unfinished analysis, retires its children and releases
those leases. Children require a live root lease and do not extend it. A
repository retires when its explicit and result-held leases are gone.
Bound job admission; pressure refuses `Busy` or `NoSpace`, never unbounded
queue growth. Lease, watch and worker retirement are provider obligations.

`State.kind` is 1 status, 2 diff, 3 blame, 4 hunks, 5 branches, 6 log,
7 stage, 8 reset or 9 checkout. While pending, `ready=false`, error/detail are empty;
page calls return `Busy`. Completion sets `ready=true` once and publishes
Modify on state and root; successful completion has empty error/detail.
The progress child reports work units, with total zero while unknown; it
does not define readiness. Completed results are immutable. Watching before
reading avoids a missed completion. A wrong page method is `Invalid`.

For file analysis and stage, `State.buffer` and `revision` identify the
captured Buffer/head. Successful reset reports the new Buffer head instead.
Other kinds, including checkout, use zero Rd/revision. After a failed reset, revision remains the
captured head; callers must inspect error before treating it as installed.

## File identity and comparison

`File.path` is relative to the opened directory: a nonempty raw byte path,
at most 4,096
bytes, slash separated, without NUL, absolute prefix, empty, `.` or `..`
components. Preserve bytes and case; never interpolate paths into a shell.
The provider prepends its private discovered prefix for Git operations.
Resolve beneath the authorized repository; no traversal outside its grant. The path selects index/HEAD identity, while `buffer` supplies
current content, even when unsaved. It must expose public
[bytes and History](../text/api/bytes.md). The caller supplies a nonzero
History head in `expected`; zero is `Invalid`, a different head is `Stale`.
The caller binds this Buffer to that path; no pathname is inferred from Rd.

Capture coherent bytes at that head, with bounded guarded reads and retained
leases. Never save, replace or create the working file for analysis. Edits
during capture fail `Stale`; persistent external repository churn fails
`Busy`. A completed result is a snapshot, not a live view. Buffer changes
and repository changes invalidate new actions, not already completed pages.

`diff` and `hunks` compare the stage-zero index blob (old) to captured Buffer
bytes (new). Untracked paths compare to an empty old blob. Intent-to-add
also uses an empty old blob. Unmerged entries fail `Unmerged`; unsupported
binary content fails `Binary`. Symlinks and submodules fail `Unsupported`
for file analysis. No external diff driver, textconv or hook runs. Required
content conversion that cannot be performed under the grants fails
`Unsupported`, never silently stages differently interpreted bytes.

`diff` is a zero-context unified patch, with Git-quoted `a/` and `b/` paths,
LF framing, and explicit missing-final-newline markers. `diff(Bytes)` reads
at most 65,536 bytes, may split encoded lines, and preserves all payload
bytes. It returns exactly min(len, total-at) bytes. `at=total` is valid;
past total is `Invalid`. Hunks and diff use the same boundaries: maximal
adjacent changed lines without context. Algorithms choose a deterministic
minimal line edit script; ambiguous repeated-line alignment need not match
a particular Git version. Raw paths and payloads are never required UTF-8.

Hunk ids are nonzero and unique only within their completed result. Line
positions are zero-based boundaries, with counts, not inclusive endpoints.
A zero count anchors an insertion/deletion before that boundary; boundary
zero includes top-of-file deletion. LF terminates a line, a nonempty final
unterminated segment is a line, an empty file has no lines. `index_at/len`
and `buffer_at/len` are byte spans of those whole lines in the respective
snapshots, including any LF. Empty spans are valid. Keep the source result
leased while selecting, previewing or acting on a hunk.

`blame` returns one Line per current Buffer line. Committed lines carry the
HEAD commit attribution, original zero-based line and historical path;
Buffer changes relative to HEAD carry absent commit, empty author/summary,
zero time/offset and the current path/line. Index-only changes do not make
an unchanged HEAD line committed. Author and summary are raw Git bytes;
time is signed Unix seconds, offset is signed minutes east of UTC.

## Stage and reset

`repository.stage/reset` take a retained successful `hunks` result from
this same repository and a valid hunk id. Unknown id/kind/repository is
`Invalid`; retired input is `Gone`. No caller-supplied patch is executed.
These calls require WRITE on the repository. Reset additionally requires
WRITE authority on the Buffer; stage requires repository/index write grants.

Both actions revalidate the captured Buffer head and affected index state
before mutation. Any mismatch is `Stale`; another job never reinterprets an
old id against new content. Stage creates the index version obtained by
applying that whole hunk to the captured index blob, preserving other hunks
and index entries. Lock the index, revalidate under the lock and publish
atomically; lock contention is `Busy`. Never overwrite a competing index
writer. Reset replaces just the Buffer hunk with its captured index bytes
through one guarded public bytes replacement, creating one History step.
The Buffer owner enforces its transaction bounds; oversized hunks fail
`NoSpace` rather than split History. Reset never saves or writes the index.
Undo/redo and later save remain owned by the Buffer.

Cancellation is effective before the action's commit cut. A committed index
write or Buffer edit survives result close; close is not rollback. Reset
revision records the installed head; stage retains the captured head.
Errors before the cut cause no mutation. If a durable index publication's
outcome cannot be confirmed, report `Indeterminate`; do not claim rollback
or retry automatically. Requery index state before another stage action.

## Status, branches and log

`status` describes disk work tree/index state, like Git status, independently
of open unsaved Buffers. Entries are sorted by raw path bytes, include
untracked files, omit ignored files, and expose Git porcelain XY bytes in
`index/worktree`: space, M, T, A, D, R, C, U or ?. Preserve both conflict
columns; rename/copy has `original` source path, otherwise it is empty.
Rename detection uses Git's normal default, not a Plugin similarity policy.

Status and branches include `Head`: full reference bytes and commit Oid.
Attached HEAD has a full local ref; unborn HEAD retains that ref and absent
commit; detached HEAD has empty reference and present commit. `branches`
lists local and remote-tracking refs, sorted by full raw ref, with full
upstream ref or empty when absent, tip commit, current and remote flags.
Only an attached
local branch can be current; remote marks refs/remotes/ entries. Detached
HEAD makes no branch current. Exclude symbolic remote HEAD aliases.

`Log.reference` is empty for HEAD or a full local or remote-tracking branch
reference, not an arbitrary revspec. `path` is empty for all paths or follows File path rules;
path filtering does not follow renames. `limit` is 1..4096. Log is newest
first in Git topological order, ties by commit id, capped at limit; total
counts that selected capped list, not all repository history. Unborn HEAD
has an empty log. Commit parents preserve commit order; author, summary,
time and offset use the blame conventions. Summary is the first message
line without its terminating LF, not a client-formatted commit message.

`Oid.algorithm` is 0 absent (empty bytes), 1 SHA-1 (20 bytes), or 2 SHA-256
(32 bytes). Preserve complete IDs; abbreviated hashes are presentation.
Absent is allowed only where explicitly described, never for a branch tip
or log commit. Unknown object formats fail `Unsupported`.

## Checkout and open Buffers

`checkout(branch)` accepts an exact full local or remote-tracking reference
from the listing, not an arbitrary revspec or option. Local checkout attaches
HEAD; remote checkout detaches at that tip, without implicitly creating a
local branch. Missing or changed target during preparation is `Stale`.
The action requires repository/work tree WRITE grants and returns a result
Resource with the same lifecycle and cancellation cut as stage.

Refuse `WouldOverwrite` when local modifications or untracked files would
be overwritten, preserving all paths, HEAD and index on this refusal. Its
`blocked(Page)` method pages those raw affected paths even though the job
failed; other result kinds/errors refuse this method as `Invalid`. Paths
are sorted and unique. No successful checkout hides unreported conflicts.
Other failures retain their real cause; an I/O failure after changes begin
is `Indeterminate`, never a claim that multi-file checkout was rolled back.

Checkout changes repository files through Git. Open Buffers receive ordinary
external-source invalidation: clean Buffers reread through their source;
unsaved Buffers/drafts retain their content and are flagged as externally
changed for the Client to resolve. A Buffer is never silently overwritten
by checkout and its History is not reset. The source owner implements that
reread/invalidation journey; this API declares no private Buffer reload.

## Bounds and failures

Pages select a zero-based `first` and 0..256 records. First equal to total
returns empty; first past total is `Invalid`. Return min(count,total-first)
records. A completed result fixes order and total, so pages need no separate
revision token. A page's total encoded answer is at most 1 MiB, including
framing; exceeding it is `NoSpace`, never truncation. Request smaller pages.
Individual fields retain the bounds in the declaration, including ref/
author 1,024, summary/path 4,096, parents 64. Oversized individual data fails
`NoSpace`; no successful record loses bytes. Check all arithmetic.

Provider storage and work budgets must be explicit before implementation;
pressure terminates work with `NoSpace`. Pagination alone does not prove
bounded result storage or latency. Progress and cancellation must remain
serviceable during history traversal, diffing and subprocess output reads.

Malformed calls fail immediately with Kernel `Invalid`; missing authority
is `Denied`. Underlying Resource errors propagate. Asynchronous failure
sets State.error to a Kernel Error name, or one of `NotRepository`,
`Unavailable` (Git executable missing), `Io`, `GitFailed`, `Unmerged`,
`Binary`, `WouldOverwrite`, `Indeterminate`. `detail` is a bounded raw
diagnostic, not a page or silently truncated stderr. Oversized diagnostics fail `NoSpace` with
empty detail. Failed result page calls return the matching Kernel error
when its name is recorded, otherwise `Unsupported`; state preserves the
specific Git cause. Empty status/log or unchanged hunks are successful
empty results, never a substitute for a failed Git invocation.

## Provider admission and servicing

Composition injects a Git-only Process grant and the FS owner's registered
Directory-Rd resolver. The resolver performs no native lookup; Process owns
canonical-root containment on its worker. This is an injected adapter service,
not a declared filesystem directory capability. Promote that capability when
Terminal or Code also needs directory identity.

A result advances only when its root, state, progress or page is read. Each
poll drains at most 64 KiB from one process stream, captures at most 64 KiB
from the Buffer (currently 16 KiB), or spends 16,384 scan operations. Process
output/completion wakes composition's existing notifier. There is no autonomous
Module servicing. These bounds support measurement; they are not a timing
qualification for every machine.

Admission allows eight repository roots, sixteen result roots and 1,024
handles. Unobserved results retire with their repository. Provider reservations
share 64 MiB, including a fixed 1 MiB owner allowance and 256 KiB per result;
completed results release temporary reservations. The native Process adapter
has its own [admission](../../host/os/process.md).

Each index/Buffer input is at most 8 MiB, patches at most 16 MiB, and status
raw/retained records at most 16 MiB and 65,536 entries. Diagnostics admit 4,096
bytes. Each snapshot admits at most 87,381 line records, edit trace state at
most 8 MiB, and a result at most 16,384 hunks. Diffing refuses `NoSpace` after
16,777,216 elementary operations; it never substitutes an approximate diff.
Index identity changes retry preparation twice, then fail `Busy`.

Index mutation uses composition's [transaction table](api/src/index.rs).
The hosted adapter admits four workers, binds each discovered worktree,
validates linked-worktree back-references and discovers its gitdir afresh.
Only index/index.lock and the Git-owned index.lock.lock candidate sidecar
are writable native paths. Under the lock it checks the captured mode/blob,
uses granted Git jobs to construct a candidate, then awaits the provider's
Buffer fence and commit cut. Cancellation kills/reaps its child before
cleaning owned locks; publication is one atomic rename plus durability fence.
