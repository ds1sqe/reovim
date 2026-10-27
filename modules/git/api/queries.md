# Repository catalogs and commit display

File paths, Oid encoding and leased result lifecycle follow the
[Git contract](../README.md). The declarations are in [lib.rs](src/lib.rs).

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
path filtering does not follow renames. `limit` is 1..4096. Log follows native
`git rev-list --topo-order` order, capped at limit; total
counts that selected capped list, not all repository history. Unborn HEAD
has an empty log. Commit parents preserve commit order; author, summary,
time and offset use the [blame conventions](../README.md#file-identity-and-comparison). Summary is the first message
line without its terminating LF, not a client-formatted commit message.


A log request resolves and pins its starting commit before traversal.
Later pages retain that history even if a reference moves; they never mix
histories. The provider captures a capped list once, rather than rerunning
an increasingly deep traversal for every page. Path filters are relative to
the directory supplied to git_open and do not follow renames.

`repository.show(commit)` accepts a full present commit Oid in this
repository's object format. An absent or malformed identity is Invalid;
other object types are Invalid and unavailable objects retain Git's failure.
The result kind is 10. `result.show(Bytes)` pages raw `git show --stat`
plus patch output, with no external diff, text conversion or signature
verification. It is independent of captured-Buffer diff and cannot edit a
Buffer or repository. Clients own the read-only presentation and byte escaping.

Branch, log object streams and show output each admit at most 16 MiB.
Branches admit 65,536 records; log's capped list admits at most 4,096.
Retained branch/log records each admit 16 MiB within the shared provider
budget. Raw author headers admit 16 KiB; public author/summary/parent field
bounds still apply. Pressure is NoSpace, never truncation. Commit objects
use length framing; summaries preserve the first raw message line, including
an empty line, without joining subsequent nonblank lines.
