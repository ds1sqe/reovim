# Guarded Buffer bytes

The `bytes/1` declaration in `src/lib.rs` is an Experimental Buffer
capability. It names raw bytes independently of the UTF-8 editing API.
History remains owned by the source Buffer. The text Module supports
ordinary eager text and a byte-only, partially resident source.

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

## Partially resident sources

When a source offers the SDK [guarded lease](../../../sdk/rust/src/source.rs)
and exceeds the existing 64 MiB eager ceiling, opening captures its length
without reading its payload. The Buffer advertises bytes, History and
publish, with no text editing declaration. Smaller sources retain their
existing eager text path. Providers without a lease retain their existing
admission behavior.

Source access holds the lease identity through pathname replacement. Each
query validates it before and after accessing retained ranges. Detected
external in-place mutation returns Stale, including cached and empty reads;
this is not an immutable snapshot against arbitrary external writers.
The Buffer retains at most four 65,536-byte source blocks, evicting by use.
Ordinary positional Read on this Buffer also has a 65,536-byte call bound;
it shortens at EOF. The guarded read above still requires its entire range.

Each byte transaction stores ordered forward and inverse patch values.
Undo, redo and goto restore them over source ranges; they never clone the
complete source. Patch payloads, the reserved read cache, and conservatively
reserved History and range metadata consume the existing Module budget: 256 MiB
by default, and four times the texts open past 64 MiB together, 1 GiB at most.
Where the open texts would pass 256 MiB together, closed ones that are saved go,
the longest closed first, and their files open anew.
The declared 4096-node History bound also limits byte-backed trees. A
transaction made at the bound takes the place of the oldest state that is not
head, not published, not what a running save will publish and not one a Client
was opened on. Its patches stay, charged once and shared by every child it had,
so each kept state still restores; a state without children gives its cost
back. Byte pressure returns NoSpace before changing the head: dropping older
states of a straight history would give no bytes back.

A handle opened with `Rights::LINK` on an unsaved head keeps that state, in a
text Buffer too, until the handle closes, its link ends or a publication moves
past it. That is what a Client goes back to when it discards its edits. A kept
state stays charged. When only kept states fill the budget, an edit is refused
with NoSpace; saving and going back still work.

Client paging and streamed publication are separate consumers of this
storage. A bounded provider alone does not establish bounded Client memory
or input-to-frame latency.

## Bounded background publication

`publish.start_save` captures one revision's source ranges and patch values.
It reserves the captured range metadata and one pending 65,536-byte chunk
against the same Module budget, or what is left of it: a full budget refuses
new edits, never a save of what it already holds.
Each job read feeds at most one chunk into SDK store staging; backpressure
retains that chunk for an offset-checked retry. New Buffer edits can proceed
while the job writes its captured revision. Plain paged Vim writes also
permit navigation and edits; commands retain their durable ordering.
A save started through `write_guard` checks the source version again before
the seal and reports `SourceChanged` instead of replacing a newer file. A
forced one names the change it may go over by version.

The FS worker retains a bounded queue, writes a sibling temporary, syncs
file content and permissions, atomically replaces the target and syncs its
parent directory. Only durable success publishes the captured History head;
a newer current head remains modified. Undo/redo retains the pinned source
baseline after replacement. Synchronous publish calls on a partially
resident Buffer return Unsupported; background publication owns this path.

Closing before seal discards the temporary; after seal the replacement
continues without its observer. A failure does not publish. Failure after
installation may leave the replacement visible without confirmed durability;
completion reports that failure truthfully. Detected backing mutation during
staging refuses before seal. This remains a guarded source, not a strong
snapshot against arbitrary external writers.

Streamed saves replace the file a symlink leads to and keep the link. They
refuse multiply linked files and unavailable atomic temporaries with
Unsupported, preserving the retained baseline inode.
Vim names the required atomic replacement. Ordinary eager saves retain their
existing in-place fallback. Store staging's declarations own the generic job
protocol in [SDK store](../../../sdk/rust/src/store.rs).
