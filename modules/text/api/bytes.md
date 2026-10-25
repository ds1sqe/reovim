# Guarded Buffer bytes

The `bytes/1` declaration in `src/lib.rs` is an Experimental Buffer
capability. It names raw bytes independently of the UTF-8 editing API.
The text Module implements it over its current eager storage. History
remains owned by the source Buffer; bounded residency is separate work.

A snapshot is the atomic pair `(revision, length)`. Revision is the
nonzero History head; length is the number of source bytes at that head.
Every read or replacement requires that revision in `expected`.
Zero is `Invalid`; a different current head is `Stale`.

`read` addresses source bytes with `at` and `len`. Its named wire limit is
65,536 bytes. Raw data uses the existing bounded `[u8; N]` sequence:
a little-endian u32 length followed by one byte per element, with no
per-element framing. A full 64 KiB read answer encodes to exactly 65,540
bytes (4 + 65,536), before transport framing. Check addition and the entire range before reading. A range
past EOF is `Invalid`; `(length, 0)` succeeds with empty bytes. A successful
read returns exactly the requested bytes from the expected revision.
Unavailable source data and transport failures retain their Kernel errors.

`replace` contains at most 256 edits. Each edit replaces `len` source bytes
at `at` with its raw `bytes`; insertion and deletion are valid here.
Apply edits in order against the evolving candidate. Check every range,
revision and bound before the atomic installation. There is no partial
application. Combined removed bytes and combined inserted bytes each have
a 65,536-byte transaction limit; exceeding either is `NoSpace`. An invalid
range is `Invalid`, and missing write authority is `Denied`.

One accepted call creates one source History child, even for identical
values, and returns its new head. The source's existing History and
publish rules own undo, redo and saving. A derived view has no second
History or independent publication point. Atomic installation follows the
[Core commit contract](../../../Documentation/Design/README.md).
