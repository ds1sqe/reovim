# Window fold snapshots

Status: Experimental, `client.folds` version 1. A fold is a whole source-line
interval presented as one row while closed. The editing owner supplies one
READ provider per window through [Context](chrome.md); NONE is unsupported.
Folds are window policy, neither a look nor Kernel data. Buffer bytes and
History remain unchanged by opening or closing a fold.

## Snapshot and fences

`revision()` returns `{ over, head, generation }`. Over is the current Buffer;
head is its History head, or content generation without History. Generation
is the owner's monotonically advancing fold revision. Closed-state changes
and text reconciliation advance it, including undo to a previous History
head. A provider must not reuse a generation for different fold state.

`closed(Query { over, head, generation, from, to })` requires that exact
revision or returns Stale. The viewport is half-open UTF-8 source bytes.
Reversed, out-of-bounds or non-boundary ranges are Invalid. Empty viewports
include folds covering their byte. A read only returns retained state; it
does not parse, perform I/O, edit or advance background work. A direct draft
reload can precede the normal editing-owner turn that reconciles folds. Row
mapping is Stale during that preparation interval, even with a current Buffer
head. The composition runs the owner normally, then retries with fresh fences;
it never substitutes unfolded geometry. Typed-ahead keys remain ordered and
use the owner's new fold generation or wait in its normal continuation.

Each `Closed { from, to, line, lines }` covers whole source lines, including
the final newline when present. From is its header byte, to is exclusive,
line is its zero-based header line and lines is the covered line count.
Single-line and duplicate candidates are removed. Nesting is preserved;
crossing intervals are invalid. Results sort by from ascending and then to
descending. All intersecting closed folds are returned, including those
starting above the viewport. More than 4096 results is NoSpace, never a
truncated snapshot. Modify on the provider requests a new frame.

`candidates(Query)` uses the identical fence, viewport and bound, returning
`Fold { range: Closed, level, closed }` for both open and closed candidates.
Level is the positive source nesting level, at most 4096. Closed is that
window's state, including children hidden by a closed parent. Candidates are
prepared outside reads. They provide the fold-column presentation facts;
the Client never rediscovers source-specific markers.

During cooperative preparation revision remains a bootstrap fence, while
candidates may return Busy. Old fences remain Stale. Closed may return an
empty set only when the owner proves every row open; otherwise it is Busy.
The Client may paint those proven open rows immediately, keeping the reserved
fold column blank until candidates settle. With unknown/closed geometry it
retains the previously painted screen and retries normal owner turns, or
shows loading before any screen exists. Completion advances generation and
emits Modify. Neither READ requests nor a timed look expiry advance discovery.

## Window and edit ownership

The editing owner retains closed state per window. Copying a window copies
its state; switching Buffers remembers it with that window's other local
view state; closing the window drops it. Source controls determine which
new candidates start closed. Closed folds
are anchored at their header byte and shift through edits. Destruction of
their range opens them. Undo restores text, not a prior closed-state snapshot.
Candidate discovery and bounded source walks belong to the editing owner,
outside snapshot reads. Source-specific controls are declared by that owner.

## Shared projection

The Client projects the outermost closed interval as one clipped, unwrapped
summary row: `+--N lines: <first line text>`, using the fold theme and fill.
Nested closed intervals remain retained for reopening their parent. Virtual
rows anchored inside a closed interval are hidden. Summary cells map to the
header line for source cursors and pointer hits; no summary byte enters text.

Painting, row motion, cursor geometry, pointer hit/scroll/seek, scrollbar and
virtual anchoring use the same folded-row builder. Fold revisions invalidate
the mapping generation and retained presentation. Stale pointer requests are
refused through the [existing mapping fence](windows.md).

Scrollbar metrics keep logical source-line coordinates. A visible summary
covers its full source-line span for the visible extent. Seeking into its
hidden lines clamps through the shared projection to its header; wrapping
and virtual rows do not introduce a separate scrollbar coordinate space.
