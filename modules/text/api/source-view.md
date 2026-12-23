# Source view factory and lease

A source view is a derived Resource whose data comes from a Buffer. The
Experimental `source_view/1` declaration in `src/lib.rs` supplies
`open(source: Rd) -> Rd` with WRITE authority at `/module/NAME/open`.
Each provider owns its view contract; the shared factory carries no codec
registry or concrete Runtime type. Sources provide [bytes](bytes.md) and
History; an editable view which forwards saving also requires publish.

Every open creates an independent derived root. The returned Rd identifies
that root. The consumer opens and retains a READ handle on it as the root
lease. First reader acquisition opens the source and establishes its watch
before taking a coherent snapshot. The last root reader retires the root
and its children and releases the watch/source handles. Child readers
require a live root lease and do not extend it. Closing a view never closes
or deletes the source Buffer itself. A `source` child, where declared, is a
READ Rd pointer to that Buffer.

Modify and Overflow invalidate cached projections. Gone propagates to the
root and children. Reads and edits revalidate the source revision around
work; stale work must not become a successful answer or source mutation.
Retries are bounded; persistent churn returns `Busy`, not an unbounded
loop. A guarded request for an older head returns `Stale`. Providers retain
underlying source errors and Kernel authority checks.

`:mount NAME` resolves `/module/NAME/open`, checks this declaration, calls
it on the current Buffer and retains the returned root's READ handle.
`:umount` restores the retained source context and closes that lease.
Closing or replacing a mounted context also releases its lease. There is
no separate close opcode and no list of hex/ELF names in Vim. Composition
selects providers through the existing declared-call boundary.

The factory and lease follow the existing syntax view lifecycle; this
contract does not change syntax's separate `view/1` query API. The hex
provider supplies an editable Buffer. Read-only providers use immutable
Client presentations without History. Their root presentation owns the
root READ lease across child navigation; leaving the subtree or umount
retires all its presentations. Vim shows these Resources read-only and
refuses mutations with E21.
A view whose text is not its source's also answers `translate/1`:
`source_edits` gives the source edits a change of the view would make and
makes none. A Client copies a file with changes the Server has no room for
by laying them over the source.
A Client admits an already versioned Buffer directly, preserves original
edit spans and uses source History. Normalizing views additionally supply
[bounded readback](readback.md); the Client and Vim apply those corrections
without rereading the whole view.
