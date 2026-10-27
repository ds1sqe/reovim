# Fixed-row presentation pages

`pages/1` is an optional Experimental presentation contract. A **row** is a
UTF-8 string ending in exactly one LF; no earlier LF occurs in it. All rows
have the same byte **stride**, including LF. This describes presentation
text, independently of the underlying Resource's byte layout.

`snapshot` returns a coherent Shape: nonzero generation, logical length,
row count and nonzero stride. Length equals rows times stride, with checked
arithmetic. Generation is opaque and scoped to this Resource; it need not
match History or another Resource's content generation.

`read` takes that nonzero generation, a zero-based first row and a count.
Zero generation is Invalid; an obsolete generation is Stale. A first row
past the row count is Invalid; exactly at it returns an empty page. Zero
count is valid in range. Return up to count real rows through EOF, with no
synthetic rows. Counts above 256 or results above 65,536 UTF-8 bytes return
NoSpace. Window repeats the generation and requested first row. Its text
contains complete rows, with exactly the declared stride per returned row.

Providers fence reads against their snapshot. Consumers validate geometry,
row boundaries, returned identity and length, and retain global byte/row
coordinates while storing bounded resident windows. Recentering a window
is not an edit and does not advance generation. Pending Client edits are
served from their resident window; a request outside it may return Busy
until those edits synchronize. Canonical corrections retain global offsets.

The Client uses this path when a presentation exceeds its existing 64 MiB
whole-draft ceiling. A byte-only large source instead opens with a small
metadata caption, preserving its source identity, History and publication;
mounting a derived presentation makes its content inspectable.

Vim's paged command surface includes counted j/k, h/l, r, gg/G and counted
line jumps, undo/redo, write, mount/umount, quit, options and resize. Search
and whole-document operators return a named unsupported message. They do
not operate silently on only the resident window. The ordinary small text
path retains its existing commands and whole-draft representation.

Paged presentations expose no fold capability (`Context.folds = NONE`).
Fold commands and fold options return a named unsupported message: a resident
page cannot establish complete marker, indentation or language folds.
Ordinary whole-text presentations retain their existing fold owner.
