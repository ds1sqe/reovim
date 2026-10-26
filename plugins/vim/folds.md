# Marker folds

Vim owns candidates and closed state per window. The Client renders the
[fold snapshot](../../clients/core/api/folds.md) through the Context binding;
fold reads never parse or change text. Candidates deeper than the window
foldlevel start closed; the default 99 preserves ordinary open markers.

The marker source recognizes `{{{` and `}}}`, with optional decimal levels.
An unnumbered opener increases nesting; an unnumbered closer decreases it.
An explicit opening level ends a previous fold at that level before starting
another. An explicit closing level sets the next line to one level lower.
Level zero is ignored. Unclosed openers extend to EOF; unmatched closers
have no candidate. Intervals become whole lines, single-line and duplicate
intervals are dropped, and nesting is retained.

The walker accepts at most 16 MiB of UTF-8 text, 4096 pending marker levels
and 4096 emitted intervals before normalization. Exhaustion returns NoSpace,
never a partial candidate set. A command reports the refusal without changing
text or existing closed state. Reconciliation overflow refuses snapshots
until the state is reconciled again; it does not invent truncated ranges.

`zc` closes the innermost visible candidate at the source cursor; a count
continues through its ancestors. `zo` opens the outermost closed candidate
at that cursor, then its nested candidates with a count. With no candidate
it reports E490. These are presentation changes, not History entries.

Closed state retains the opening marker byte and its nesting identity.
Edits move that anchor with the same edit used for window positions, then
reconcile it against the current marker source. Removing its marker or range
opens the fold. Undo restores bytes and moves surviving anchors; it never
restores a previous closed-state snapshot. Copying a window copies its fold
state; subsequent changes are independent. Buffer switching remembers it
with that window's local view. Closing the window drops its state.

`za` chooses open or close once, then applies its count as zo or zc would.
`zM` closes all and sets foldlevel=0; `zR` opens all and sets the maximum
candidate level. Counts do not change those two commands. `zj` seeks the next
visible fold start; `zk` seeks the previous visible end, with counts. Hidden
children do not introduce navigation stops. `zv` opens every closed ancestor
covering the source cursor without changing foldlevel. Cursor source identity
survives close/all commands; the shared projection paints it on the summary.

Foldlevel changes recompute closed state. Explicit overrides of surviving
candidates persist through edits; new candidates follow foldlevel. Prepared
candidate snapshots include source nesting levels for the fold column. A
validated column click toggles the exact displayed candidate and places the
cursor on its header, including an inactive window, without changing another
window's folds. [View options](../../clients/core/api/view-options.md) owns
option validation and column geometry.
