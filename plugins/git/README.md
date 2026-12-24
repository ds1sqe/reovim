# Git presentation

The portable Plugin consumes public Git declarations and Client drafts.
Composition loads `Git::booted()` at `/self/git` and calls `tick` between
input turns. Frame/looks queries never advance Git. The provider owns Git
processes, captured comparisons and mutations; the Plugin never shells out.

A listed draft with a source can publish a `/self/git/N` node offering
Client `git/1`, with a `looks/7` child. Only files under the configured
filesystem root can take a presentation slot.
On admission, the Plugin opens the file's directory. The provider finds
the enclosing repo within the FS grant and resolves the relative path. Multiple
repositories and linked worktrees are independent; nonrepositories stay
quiet with no signs. Directory aliases share a retained native repo scope.
Up to eight files shown at once have Git signs. Hidden files keep their
installed signs and repository until a shown file needs a slot. Hiding a
file closes its automatic comparison. A shown file with a current installed
result keeps its normal requery deadline. Each idle turn advances one
returning file's first due comparison, then one other shown or busy file.
Both groups rotate independently. The host checks input before each turn
and waits at most 1 ms while a returning comparison is in progress.
A new file or changed revision starts comparing on the first idle turn
that services it. The least recently shown hidden file yields first. A
stage, reset, preview or blame keeps its slot until the user operation
finishes. If all slots are shown or busy, the ninth shown file opens
without signs or a message. It can acquire signs on an idle turn once
a slot is free. An explicit Git command can acquire a slot immediately
or report its capacity refusal on the row.

A retained successful hunk result owns selection identity. Each admitted
file has one installed and one pending result, with at most 16,384 hunks
and 87,382 line boundaries per result. Each file's slice advances one
result/page or captures at most 16 KiB of line boundaries.
Git-provider pressure remains a truthful Busy/NoSpace failure. Draft close
and Plugin unload retire queries, result leases and marks.

Marks show committed server Buffer revisions. The existing Insert-exit
flush makes edits visible after Esc; marks may lag during Insert. The
Plugin never saves or silently flushes. Buffer revision changes trigger
new work for shown files. A shown file normally becomes due for another
index comparison one second after the last one started. If a step fails,
the one-second wait starts at the failure. A successful stage or reset
makes the file due immediately. External index changes appear when idle
turns finish a new comparison. The last completed signs stay on screen
while work runs. The Git `looks` answer is settled. A change to the signs
announces `Modify` on `looks`, so the TUI can draw them without a key.
Commands use the new result even when its signs are unchanged. Agents can
follow work through the result's `progress` and `state` cells.

Each explicit command gets its own answer. An unchanged automatic failure
produces one notice, including Git's error name. Discovery or refresh
records `Git: NoSpace <file>` in `:messages`, leaving the row free. Without
a notification View that notice uses the Plugin's message stream.

Signs use the existing semantic meanings: additions `+` green, changes `~`
yellow, deletions `_` red. Source lines are zero-based. Pure deletion marks
the preceding surviving line, clamped to zero for top/empty content. A
replacement marks all its new lines. The TUI composes these Sign records
with number columns; Chrome 4 extends the pulled-forward Sign slice.
`signcolumn=yes/auto/no` is implemented; number mode remains later work.

Vim owns `]h`/`[h`, counts and wrapping. In a selection they move its
end. Navigation reports `Hunk N of M`
and marks a wrap in the message. Its normal bindings are Leader ghs to
stage, Leader ghr to reset, and Leader ghp to preview; the corresponding
GitNextHunk, GitPreviousHunk, GitStageHunk, GitResetHunk and GitPreviewHunk
commands also use the public presentation declaration.

Stage/reset require an unchanged, flushed draft and the retained captured
revision. Pending/moved edits refuse Stale with a clear message. If the
draft changes while an uncommitted action is running, its observer closes
before another provider step. Accepted stage publication survives close;
a changed-draft notice names that possibility and requires refresh before
retry. A reset reloads a still-unchanged clean draft
through the public draft API; later user edits are preserved. Provider
commit-cut and Indeterminate semantics remain authoritative.

No float declaration is available on this base. Preview therefore streams
only the selected hunk to the existing Plugin message surface, with a
4096-byte presentation bound; oversized previews fail NoSpace. Its reads
are sliced outside drawing and never change source bytes. Floats remain
owned by the Chrome stack. Unflushed Insert analysis needs a separately
agreed view contract; the lead tracks that follow-up explicitly.

GitBlameLine (Leader ghb) captures the current committed Buffer head and
zero-based source line without requiring a completed hunk query. Completion
checks draft generation and server head; a moved draft drops the stale result.
The message identifies file/line, author, relative author date, summary and
short hash, or `Not committed yet`. Relative dates use the public Kernel
wall clock; scheduling uses the composition's monotonic clock. No Eol
placement is available on this base.

GitBranches (Leader gb) and GitLog (Leader gl) stream 32-record pages into
Chrome picker/3. The log retains at most 4096 commits in pinned native
topological order. Labels visibly truncate to Chrome's limits; raw branch
references and full commit identities remain private selection values.
The current branch is marked `*`. Picker callbacks only queue an opaque id;
the next service turn starts the selected public operation. Cancellation
closes analysis and restores editing focus. One picker journey is admitted
at a time, independently of per-draft blame work.

Checkout never flushes or saves. Its observer belongs to the service, so
closing the originating draft does not cancel an accepted switch. The app
composition must retain the service while driving it. Terminal completion
reports Git's outcome and requeries actual HEAD, including after an
Indeterminate outcome. It then refreshes remaining Client drafts through
public draft.refresh, one leased job at a time. Changed clean sources reload;
dirty drafts retain their bytes and report external conflicts. There is no
watcher or automatic retry of a failed checkout. The Module owns exact raw
stderr; Client messages escape terminal controls and are bounded to 4096.

A selected log entry requests repository.show and reads at most 16 KiB per
turn. The complete stat-plus-patch presentation admits at most 64 KiB raw
bytes, otherwise NoSpace; no patch is silently clipped. UTF-8 display escaping
is bounded to 256 KiB. At most eight immutable displays are retained. Each is
a READ-only Plugin source opened through client.open, with no writable Text
History, save, or edit path. Its final reader retires it. Plugin unload still
retires all resources in standalone compositions.
