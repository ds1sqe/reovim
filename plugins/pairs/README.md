# Insert pairs

A no_std Client Plugin loaded at `/self/pairs`. The app loads it by default.
`/self/pairs/pairs` is the composition option: write `true` or `false` to enable
or disable pairing. Changing it drops provenance. For example, in the app's
`reovim/init` startup file:

```text
"false" | put /self/pairs/pairs
```

The terminal Vim parity harness writes that line to its isolated init file in
[parity.sh](../../apps/reovim/parity.sh). The in-process Vim corpus composes no
pair provider. Both keep the reference Vim behavior for the whole corpus.

## Contract and editing authority

The [Client declaration](../../clients/core/api/src/lib.rs) owns `pairs`.
The optional provider is `/self/pairs/resolve`. Vim's host asks `before`
about known owned step-over, accepts a declined scalar through its engine,
then calls `accepted` with the actual UTF-8 start, cursor and visible draft
generation. These calls read no syntax. A first pending key may make one
bounded exact attempt; subsequent queued scalars always dispatch immediately.
The provider reads that draft's READ syntax child, never a separate view.

Composition calls `Editor::poll_pairs` when no input is ready. An exact
syntax read may return Busy and keeps its shared parse slice/window limits.
Each poll advances one accepted scalar against exact facts for the current
generation. New input restarts partial replay. Completion returns one
checked replacement and insertion cursor; the host fences generation again
before applying it. Syntax view generations are not draft generations.
Engine bookkeeping updates marks, undo and cursor for generated edits too.

Pending opener anchors are private byte positions: the run's origin plus
its UTF-8 prefix widths. Contiguous accepted input advances their right
boundary. The retained run lets virtual owned step-over credit a typed
closer before inserting any missing suffix. The existing policy handles
nested pairs, quote promotion, tag names and tentative angle withdrawal;
no authored closer becomes owned. Admission retains at most 64 opener
candidates plus existing owned suffixes, and at most 1 MiB of accepted input.
Resolving work still obeys the owned-suffix bound. Exhaustion cancels pair
work while retaining the accepted text; input never waits for room.

An active host reserves two draft edits before starting pair work. While
work is pending it makes no further reservations. Active pair insertions
and generated edits use draft `replace_pending`: edits inside the last
uncommitted insertion compose before the capacity check. A full chunk falls
back to an ordinary scalar edit; it does not cap the insert session. A late
suffix retains the declared composition bound. This keeps a long
scalar run and its late closer in one undo step. It never amends committed
History or syncs an insert revision. Disabled pairing uses ordinary edits.
The [draft declaration](../../clients/core/api/src/lib.rs) owns generation,
capacity, composition and edit-size refusal semantics.

A non-scalar key cancels pending generation and provenance before running
normally. Escape or Ctrl-C leaves Insert while retaining accepted text.
Foreign edits, stale or failed queries and malformed decisions discard
pending pair work and retain accepted draft content. An edit refusal reads
that accepted draft back into the engine, preserving its pending revision.

## Policy and provenance

Without syntax, only `( [ { " '` generate their matching half. With a tree,
[node facts](../../modules/syntax/TREE.md) select the innermost parsed language,
including Markdown injections. Structural facts guide Client policy:

- `<` expecting tag_name offers `></>`. The tag_name child supplies the name
  as keys arrive, producing `<p></p>`; `>` steps over its owned half.
- `<` with a proven type_arguments context owns `>`, including numeric const
  generics. An expression path/name gets a tentative owned `>`; a parsed
  numeric, literal, call or field value in a binary expression withdraws
  only the owned angle closers. Other nested suffixes stay intact.
- Python `'` owns its closer. The second key steps over it; a third quote at
  that same owned boundary becomes a three-byte string_start and gets `'''`.
  Authored quote text has no promotion provenance.

Only generated suffix bytes are owned. Matching typed closers step over those
bytes. Nested suffixes shift with accepted insertions. Movement, non-scalar
edits, reload, disabling, a different draft, source mismatch or stale answers
clear provenance. A watched draft event stream distinguishes the accepted
scalar and generated suffix from unrelated edits, including writes of identical
bytes; overflow clears ownership. The provider retains one active draft, its expected visible
bytes and at most 64 owned suffixes. Switching drafts clears that state; it
never adopts authored closers. Provider reload drops all retained state.

The Plugin knows no colour, viewport, filesystem or native parser details.
The syntax Module reports parser facts; this Plugin owns pair/edit semantics.

HTML void-tag closure is not inferred when an owned end tag masks implicit
closure in the current tree; `<br>` can retain `</br>`. The limitation and its
parser facts are recorded in the syntax contract linked above.
