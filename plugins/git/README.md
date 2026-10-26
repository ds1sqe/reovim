# Git presentation

The portable Plugin consumes public Git declarations and Client drafts.
Composition loads `Git::booted()` at `/self/git` and calls `tick` between
input turns. Frame/looks queries never advance Git. The provider owns Git
processes, captured comparisons and mutations; the Plugin never shells out.

Each source-backed draft under the configured filesystem root has a
`/self/git/N` node offering Client `git_hunks/1`, with a `looks/4` child.
It opens the file's directory; the provider discovers the enclosing repo
within the FS grant and privately resolves the relative file path. Multiple
repositories and linked worktrees are independent; nonrepositories stay
quiet with no signs. Directory aliases share a retained native repo scope.
A retained successful hunk result owns selection identity. The Plugin keeps
at most eight drafts, one installed and one pending result per draft, and
at most 16,384 hunks and 87,382 line boundaries per result. A service turn
advances one result/page or captures at most 16 KiB of line boundaries.
Git-provider pressure remains a truthful Busy/NoSpace failure. Draft close
and Plugin unload retire queries, result leases and marks.

Marks show committed server Buffer revisions. The existing Insert-exit
flush makes edits visible after Esc; marks may lag during Insert. The
Plugin never saves or silently flushes. Buffer revision changes trigger
new work; a one-second requery observes external index changes. Pending
marks retain the previous completed snapshot until replacement. Repeated
unchanged failures produce one notice, including Git's actual error name.

Signs use the existing semantic meanings: additions `+` green, changes `~`
yellow, deletions `_` red. Source lines are zero-based. Pure deletion marks
the preceding surviving line, clamped to zero for top/empty content. A
replacement marks all its new lines. The TUI composes these Sign records
with number columns; Chrome 4 extends the pulled-forward Sign slice.
`signcolumn=yes/auto/no` is implemented; number mode remains later work.

Vim owns `]h`/`[h`, counts and wrapping. Navigation reports `Hunk N of M`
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
