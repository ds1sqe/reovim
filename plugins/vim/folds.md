# Window folds

Vim owns candidates and closed state per window. The Client renders the
[fold snapshot](../../clients/core/api/folds.md) through the Context binding;
fold reads never parse or change text. Candidates deeper than the window
foldlevel start closed; the default 99 preserves ordinary open markers.

## Marker source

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
text or existing closed state. After a reconciliation that overflows, the
snapshot is an empty list until the text is within the bounds again; it
does not invent truncated ranges.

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

`zC` closes every fold around the line, and `zO` opens the closed one there
with every fold closed in it. Neither takes a count. `[z` and `]z` go to the
first and the last line of the open fold around the cursor, from there to
those of the fold around it, and with a count that many folds out. They are
motions: an operator takes the text up to that line, and a selection grows.

## In a selection

`za zv zj zk zM zR` do in a selection what they do in Normal mode, and it
stays: `za` and `zv` look at the cursor's line. `zo` and `zc` are operators
there, as in nvim. They open or close one level at every line selected, take
no count, and end the selection. `zO` and `zC` are too, for every fold at
those lines.

`.` types them again, but not one that failed, as `zj` does with no fold
below. A fold they close adds no lines to the selection `.` makes: only one
that is closed where the selection starts is taken whole.

## Moves into a closed fold

A move that ends in a closed fold opens every closed fold the cursor is in,
so the next command takes a line and not the fold. Which moves do is told
by their kind, with the kinds of nvim's default `'foldopen'`:

| Kind | Moves |
| --- | --- |
| hor | `h l 0 ^ $ w W b B e E f F t T ; ,`, Left, Right, End, `<BS>` |
| mark | `'x`, `` `x ``, Ctrl-O, Tab, when the line changes |
| percent | `%`, when the line changes |
| search | `/ ? n N * #`, also where the match is under the cursor |
| undo | `u`, Ctrl-R |
| quickfix, tag | a place given by a list, a reference or a command |

`j k G gg H M L ge [z ]z` and Home open none. Nor does a motion under an operator,
a key that a macro or `.` types, or a move that fails; a word motion fails
when the text ends before its count. A selection's moves open folds as well.
There is no `:set foldopen`. After an undo of indent or syntax folds the fold
opens when its new range is known.

A search that starts in a closed fold starts from the fold's last line, or
from its first when it goes backwards.

## Levels

Foldlevel changes recompute closed state. Explicit overrides of surviving
candidates persist through edits. An edit closes no open fold: a new candidate
over a line that was in sight is open, and so is one inside a fold that stays
open. Any other, such as lines put on their own, follows foldlevel. Prepared
candidate snapshots include source nesting levels for the fold column. A
validated column click toggles the exact displayed candidate and places the
cursor on its header, including an inactive window, without changing another
window's folds. [View options](../../clients/core/api/view-options.md) owns
option validation and column geometry.

## Indent source

Foldmethod=indent derives levels from actual leading spaces and tabs, with
window tabstop and effective shiftwidth. Levels are floor(columns/shiftwidth),
clamped at nvim's default foldnestmax 20. Blank lines and lines whose first
nonblank character occurs in foldignore inherit the lower surrounding level;
a missing neighbour contributes zero. Foldignore defaults to #. Whole-line
normalization and the same controls/projection apply to either source.

Closed overrides follow the surviving header and mapped range end before
matching depth, which may change when indentation levels shift.

A retained line-length/minimum-level index owns byte/line conversion and
nearest lower-level boundaries. One-line edits classify only replaced source
lines and neighbouring ignored runs, then update their index paths and
intersecting candidate regions. Unchanged source whitespace is not re-walked.
Line insertions/removals resize retained metadata in cooperative slices.
Source/indent-option changes rebuild the source index, also in slices.

A normal owner turn performs at most 4096 classification/index work steps,
64 KiB of source bytes and 128 bounded index queries. The source accepts
16 MiB, 262144 indexed lines and 4096 normalized candidates. Candidate/source
exhaustion returns NoSpace, never a truncated answer. Exceeding the line bound
instead reports "file too large for indent folds" once and explicitly serves
no folds for that state. Buffer bytes and History remain intact.

Read operations never advance work. Pending candidates are Busy; closed rows
are Busy unless the owner proves them all open. Default foldlevel=99 permits
immediate open geometry, except where retained explicit closed overrides make
that proof false. The Client keeps the last painted screen for unknown closed
geometry and schedules normal turns. Typed fold commands stay queued in order.
Esc consumes the queued fold-dependent chain, discards its work incarnation
and starts current-head preparation on the next owner turn. Source switch and
window retirement drop obsolete work. The existing pending cell shows folds;
ordinary source text input can proceed while geometry is provably open.

## Syntax source

Foldmethod=syntax consumes exact `syntax.view.folds` answers from the draft's
synchronized syntax child. The Host queries only on normal owner turns,
through Core's existing generation fence, then rechecks draft generation.
Vim retains the request on Busy and uses existing completion events/ticks;
provisional syntax paint is ordinary pending work. No fold READ parses,
queries syntax or advances normalization. Source switches and Esc retire
requests; answers from another fold incarnation are Stale.

Source-relative intervals expand to whole lines. Single-line and equal-row
duplicates are discarded, without merging distinct provider intervals or
inventing spans across injection gaps. Nesting is retained up to the candidate
bound. A crossing interval with a later header is dropped; the first such
answer reports its dropped count once for that source state. Malformed byte
spans are Invalid. Bounds are 16 MiB, 4096 candidates and 262144 source lines;
normalization shares the bounded owner-turn work/byte/query limits above.
Exhaustion is NoSpace, never a partial set or an indent fallback.

Unsupported serves no folds and reports a missing query once. Stale and other
provider failures serve no folds either until text/source changes.
While parsing or normalization is pending, closed header anchors follow every
edit and reconcile only when the exact candidate set is installed. Unknown
closed geometry holds the painted frame; it never flashes unfolded rows.

During pending preparation zR applies an all-open override immediately;
that proves open geometry and admits following source input. zM records
all-closed intent immediately and keeps following keys queued until exact
geometry arrives. zc/zo/za/zv/zj/zk wait in order. Command, Insert and Replace
input continue; Esc in Insert retains its ordinary mode transition. Esc in
a queued fold-dependent chain cancels that chain. Foldlevel=99 alone does not
prove syntax candidates open, since syntax nesting is not capped at 20.
