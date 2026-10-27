# Command output observer

Experimental command_stream/1 adapts the existing Interface
[process observer values](../../kernel/interface/src/process.rs) to a
Resource. It adds no native process, worker, Kernel opcode or execution
system. The provider owns work; a receiving Client owns presentation.

A returned Resource advertises command_stream/1. Keep a READ/WRITE handle
while consuming it. read({stream,len}) selects Out or Err and consumes at
most 65,536 bytes, distinguishing Pending, Data and Eof. A provider advances
at most one bounded owner turn per read and never waits for new output.
len must be 1..=65,536. Two pipes drain independently; neither may grow
without bound or make the other pipe lose data.

wait() observes the existing process Status without advancing work:
Running, Exited(code), Signalled(signal), or Failed(cause). Nonzero exit is
data. Completion does not discard buffered output; drain both pipes to Eof
before releasing the observer. Terminal status remains observable until
release. The process Read/Status/Stream/Error types and their vocabulary
are reused directly, with SDK wire codecs.

progress() returns zero or one Resource. Inspect its declarations to select
the progress decoder; reading progress never drives work. The provider owns
units and timestamps. Clients own ETA, terminal rendering and visibility.

cancel() requires WRITE and requests cancellation without joining or
waiting. A terminal outcome is preserved. Last observer close cancels
unfinished work, releases retained handles and retires the Resource.
Repeated cancellation is harmless while the observer remains open.

Legacy byte streams retain their existing READ behavior. A receiving Client
selects the declared command capability when present; other consumers must
not infer its shape from payload size or mistake Pending for Eof. Consuming
only stdout does not establish the command's final status or stderr outcome.

Raw Resource READ may expose stdout at its current forward byte frontier,
with Busy for Pending and Stale for replay. This does not imply seekable
or retained bytes. Consumers use the declaration for complete observation.
