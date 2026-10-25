# Bounded canonical readback

The Experimental `readback/1` capability is optional on a Buffer which
normalizes text edits. Ordinary text Buffers do not advertise it. A Client
uses it to refresh canonical corrections without rereading the whole view.

`changed(expected)` returns the last accepted call's canonical overwrite
patches. A patch replaces exactly `text.len()` existing bytes at `at`;
there are no insertions or deletions. Patches are sorted, non-overlapping,
at most 256, with combined text at most 65,536 bytes. `length` is the
current text length. Every range fits it, with checked arithmetic.
An exceeded bound is `NoSpace`, never clipped text. The caller validates
all ranges, bounds, text boundaries and revision before installing any.

Tokens belong to the Resource supplying this API. A server Buffer uses
its source History head; a Client draft uses its visible content generation.
`expected` is the token before the operation that produced corrections;
`revision` is the token after it. Zero expected is `Invalid`. The provider
retains only the last accepted call's before/after tokens and touched
regions. A mismatched expected or moved source is `Stale`; stale patches
must not be installed. Underlying source errors propagate.

Hex returns complete canonical touched rows, guarded by the source head.
The Client reads those bounded corrections after acceptance and before
clearing pending spans. It increments generation only if canonical bytes
differ, then exposes those same corrections through this API using its
pre-sync and post-sync generations. Vim applies bounded spans to its
existing text, preserving marks and recording no user edit or undo entry.
Normalizing views require this capability; there is no whole-view fallback.
