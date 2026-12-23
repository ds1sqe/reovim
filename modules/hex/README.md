# Hex view contract

The Experimental declarations live in [api/src/lib.rs](api/src/lib.rs).
A hex view is a text-compatible derived Buffer over a byte Buffer. It uses
[source_view.open](../text/api/source-view.md) at `/module/hex/open`;
that owner defines leases, invalidation, mounting and closing. The portable
Module implements the projection over guarded byte access, including lazy
large-source storage.

The root has READ and WRITE rights for its declared calls. It supplies
ordinary READ text, `hex/1`, `text/1`, [readback](../text/api/readback.md),
[fixed-row pages](../text/api/pages.md), History and publish.
History and publish forward to the source; the view owns no undo states.
All revisions below are source History heads. Undo/redo on either context
therefore changes the same bytes, and saving writes source bytes.

## Rows and bounded reads

`snapshot` returns an atomic `(revision, length)` of source bytes.
`rows` takes a nonzero `expected` head, a zero-based row index `first`,
and `count` of at most 256 rows (`NoSpace` above that limit).
Zero expected is `Invalid`; a changed head
is `Stale`. The address of a row is its checked index times 16. A page
starting at the row count is empty; past it is `Invalid`. Return up to count
real rows through EOF. An empty source has no rows. Each `Row` holds its
source byte address and one to sixteen real bytes; no padding bytes are
synthesized in the record. A zero-count request is valid in range.

A viewport needs only snapshot and its requested page; it never needs a
whole-file dump. Each source read uses the guarded [bytes API](../text/api/bytes.md).
The optional generic pages declaration exposes the same canonical rows;
Client, Vim and TUI can retain bounded windows with global positions.

## Canonical text

Ordinary READ is an ASCII projection of those same rows. Address width is
`max(8, hex_digits(max(length - 1, 0)))`, derived from the coherent source
snapshot and fixed across its rows. It widens only beyond 4 GiB. Addresses
and byte nibbles use lowercase hexadecimal. A row consists of the address,
`": "`, eight groups of two bytes (four hex digits per group, one space
between groups), two spaces, sixteen ASCII cells, then LF. Printable bytes
0x20 through 0x7e appear literally; other bytes appear as `.`. Missing bytes
in the final row are spaces in both lanes and cannot be edited.

For the ordinary eight-digit address, the row stride is 68 text bytes and
the ASCII lane starts at byte 51. In general stride is address width + 60;
the ASCII lane starts at width + 43. Byte `i`'s high nibble starts at
`width + 2 + (i / 2) * 5 + (i % 2) * 2`; its low nibble follows it.
This layout follows [xxd](https://github.com/vim/vim/blob/master/runtime/doc/xxd.1)
grouping and is accepted by `xxd -r`; final-row ASCII padding is canonical
view text. For example:

```text
00000000: 0001 0203 0405 0607 0809 0a0b 0c0d 0e0f  ................
```

## Translating edits

The existing `text.replace` and `replace_many` carry original view-byte
spans. Accept only length-preserving spans wholly inside real nibble cells
or wholly inside real ASCII cells. Nibbles accept 0-9, a-f and A-F. ASCII
cells accept 0x20 through 0x7e, including `.` as the literal source byte
0x2e: changing a displayed `.` to `.` can change a nonprintable source byte.
Editing a nibble preserves the other nibble of its source byte.

Apply multiple spans in order against the evolving candidate and regenerate
both lanes after each span. Translate the whole call into one guarded
source `bytes.replace`; revalidate before installation. It creates exactly
one source History child on acceptance, including identical-value edits.
`text` retains its existing expected=0 convention by capturing the current
source head; a nonzero expected must match. Source byte calls always use
the captured nonzero head. An edit racing a source change returns `Stale`.

`translate.source_edits` answers those source edits, in order and of the
same length, and makes none; `expected` and refusals are as above.

Insertion, deletion, Unicode, offsets, separators, newlines and missing-byte
padding edits are `Invalid`, with no source effect. A span crossing lane or
formatting boundaries is also `Invalid`. Source write denial is `Denied`;
translated edits exceeding the source transaction budget are `NoSpace`.
Clients retain explicit spans rather than infer changes from the displayed
diff, admit a versioned view directly and refresh canonical lanes after an
accepted edit. Vim contains no hex edit opcodes or formatter.

## Canonical cache and corrections

A view retains at most 8 MiB of canonical text, only the contiguous prefix
actually requested. Reads beyond that bound render just their requested
range without caching it. Each read is fenced by the source revision and
size. Accepted cell edits refresh only touched cached cells; external
Modify or Overflow clears the prefix. Retirement frees it.

`readback.changed` returns the last accepted text call's complete canonical
rows, keyed by its before/after source History heads. Source movement or
an unknown baseline is `Stale`. Clients validate the bounded corrections
and update their draft and Vim text by spans; there is no whole-view
readback after an accepted edit. Large presentations use generic fixed-row
pages during opening and history traversal, retaining global coordinates
without a resident prefix. Small presentations keep whole drafts.
