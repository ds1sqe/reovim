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
The optional provider is `/self/pairs/resolve`. Vim's host records the key,
asks `before` about owned step-over, accepts a declined scalar through its
normal engine, then asks `after` with the accepted scalar's byte start and
insertion cursor. The provider reads that exact draft and its READ syntax
child, never a separate syntax view. Each handled answer is one checked
replacement and insertion cursor. An active before reply makes the host call
`draft.reserve(2)` before accepting the scalar: prior pending edits flush only
when necessary, keeping the scalar and generated edit together across capacity
boundaries. Disabled pairing skips reserve entirely. The host applies normal draft
edits without syncing the insert revision. Undo removes the typed opener and
its generated half together. Owned step-over also re-reads syntax, so a
completed call can prove that a tentative angle must be withdrawn.

An exact syntax read may return Busy. The host retains that accepted key's
request across frames and queues subsequent scalar input in order. No frame
spins or forces a synchronous parse. A queued non-scalar key, such as Backspace
or movement, cancels pending generation and provenance, then runs normally.
Accepted text remains until that command changes it. Escape or Ctrl-C cancels
pending generation and leaves Insert while retaining accepted text. Stale or
failed queries discard pending generated edits and keep accepted text. Every completed answer is
fenced against the host's current draft bytes before application. Engine
bookkeeping updates marks, undo and cursor for generated edits too.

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
