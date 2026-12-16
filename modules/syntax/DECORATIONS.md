# Decorations query projection

A decoration is a named source interval from an installed query, without
colour, priority or conceal policy. A viewport is the half-open source-byte
range requested by its consumer. The [declaration](api/src/lib.rs) owns wire
records, generation fences and answer bounds. [TREE](TREE.md) owns the shared
forest, parsing window and source coordinates.

## Ownership

`decorations(range)` evaluates each intersecting parsed language's installed
`decorations.scm`. The Markdown Plugin owns its Markdown and inline Markdown
queries under [queries](../../plugins/markdown/queries); composition installs
them beside highlights through `scripts/syntax-install.sh`. Highlight queries
do not determine decorations. There is no runtime query registration or
caller-supplied query source.

The syntax module treats capture names as opaque query data. The Plugin maps
them to looks; it owns marker concealment and construct presentation. Code
and Spell keep their existing object/token reads. No generic query registry
is implied by this one consumer.

## Results and failures

Return whole adjusted captures intersecting the viewport, including captures
which begin outside it. As with objects, intervals remain whole across gaps
in an included document. Apply query offsets, omit predicate helpers starting
`_`, retain repeated captures from one or different matches, and sort by
start, descending length and kind. Do not aggregate repeated captures as
objects/folds do. Syntax errors remain tree data.

These cases mirror folds' [query contract](TREE.md):

- An absent query on one tree contributes none. No applicable query on any
  intersecting tree is `Unsupported`, as for absent fold queries.
- A present malformed/unsupported query is `Unsupported`, as for malformed
  fold queries. It is never replaced by an empty successful answer.
- A valid query with no matches, including an empty viewport, returns an
  empty settled result, as for an evaluated fold query with no candidates.
- Allocation, capture, match and work exhaustion are `NoSpace`, as for folds;
  no partial calculation is published as settled success.
- Reversed/out-of-source ranges are `Invalid`. Source/stale/sticky parse
  failures propagate, as for the other reads.

The work scope differs deliberately: folds cache the whole generation's
candidates; decorations evaluate and retain one viewport. Captures outside
that viewport cannot by themselves exhaust its answer bound. Query patterns
which match a wider dependency still share the match/work bounds.

## Progress and provisional presentation

Shared hosted jobs compile queries and parse forests. Until a complete
projection exists, pending compilation, parsing or evaluation returns `Busy`.
Foreground query evaluation shares a 4 ms slice and 8 ms pause with folds.
Cursors and work accounting resume across reads. A viewport change
cancels unfinished evaluation; an edit or forest replacement invalidates it.

A completed viewport projection is retained separately from unfinished work.
The projection uses the accepted edit's byte coordinates. Matching lines
at either end of a replacement keep their captures. The viewport expands
at its edges to cover inserted bytes. Captures use half-open intervals,
so an insertion just before or after a capture stays outside it. A capture
with no surviving bytes is omitted. The forest uses the full original edit.
While exact work is pending, a request covered by that shifted
viewport can return those captures at the current generation with
`settled: false`. They are provisional meanings, never exact syntax or a
fallback parser. Cold has no projection to shift; requests outside retained
coverage remain `Busy`. A sticky failure or exhausted bound is an error,
never concealed by provisional success. Exact completion replaces the retained
projection atomically and answers `settled: true`.

One view retains at most one completed and one unfinished set, each bounded
to 4096 captures, with one query cursor/neighbourhood walker. They share the
existing 1,000,000-unit work and 256-match limits and forest bounds. Closing
the view releases both sets and cancels pending work. These safety bounds do
not prove the frame budget; actual input/frame workloads provide that evidence.

Consumers preserve source bytes, use settled facts for exact operations and
request another frame while presentation is provisional. The Markdown looks
journey must carry that same settled fact to the TUI's existing continuation
mechanism; it must not create a second pending signal. Missing grammar/view
or applicable query yields plain text for that unavailable language, with
no Plugin parser fallback.
