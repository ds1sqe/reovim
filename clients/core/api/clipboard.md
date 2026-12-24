# Clipboard jobs

The Experimental `clipboard/1` declaration in [src/lib.rs](src/lib.rs) is
offered by `/self/dev/clipboard`. `start_read` requires READ;
`start_write(text)` requires WRITE. Each returns a distinct Resource with
[client.job](client.job.fipe), READ rights and nonblocking `poll()`. Text input
and successful read output have a one MiB bound. Native tool stdin/stdout/stderr
travel through the granted [Process
table](../../../kernel/interface/src/process.rs), with native [limits and
cancellation](../../../host/os/process.md).

The caller opens and retains a READ handle on its job, polls completion, then
closes it. Each poll pumps one bounded transport step.
Closing an unfinished clipboard job drops its process observer and
requests cancellation without waiting. Unloading its Client Plugin closes its
handles. A completed job remains readable until closed; no partial payload is a
successful clipboard read. `done=false` has no output/error; `done=true` has
either output or one Kernel Error name, in the Client's existing lowercase
spelling. Writes succeed with empty output. This uses the existing Client job
lifecycle, not local Pending replies.

Composition injects the clipboard backend separately from Kernel Module process
services. The desktop adapter grants only the selected clipboard read/write
executables, resolved to absolute paths at assembly, with a captured environment
allowlist. No command string or request-supplied program reaches the clipboard
service. Writes discard stdout/stderr and reads capture only stdout, preserving
clipboard daemons without retaining their diagnostic descriptors. Clipboard
tools have a one-second maximum lifetime. Their failure, timeout or signal
resolves as a failure; no accepted write claims that an unconfirmed OS clipboard
update succeeded. Some desktop tools intentionally daemonize on success to
retain ownership of clipboard data; a successful operation does not undo that
side effect.

The Client pumps at most four active clipboard jobs per service pass, rotating
fairly through them. Output arrival, write-capacity recovery and terminal
outcomes wake the existing terminal notifier. The worker owns native waits, I/O
and child reaping; neither a device slot nor a frame waits for the tool.
Existing shared job admission also bounds observed clipboard jobs to 64 per
Client.

Failures publish a warning to the existing log/notification stream, without
clipboard contents. Collection publishes that warning before the consumer can
close the failed job; otherwise a fast poll/close could hide failure from
background servicing. Repeated polls do not repeat the warning. Vim paste
retains its continuation and job across frames; cancellation or failure resolves
the continuation and releases its handle. Yanks and `point -yank` retain write
jobs while editing continues. `<Leader>y` copies a home-abbreviated
[reference](../../../apps/reovim/references.md) to the cursor's line or the
selection to the unnamed register and clipboard. Visual `<Leader>Y` adds the
selected lines in a fence tagged with the file's syntax language. The unnamed
register holds that block linewise, so `p` puts it below the current line and
`P` above. Both keys report the reference on the row. A clipboard failure
keeps the local register.

## Legacy cell operations

The same Resource still supports ordinary byte reads and writes. A write at
offset zero accepts queued work and returns the byte count; acceptance is not
completion. Later failure is a notification. Nonzero write offsets are Invalid.
Input exceeding the clipboard bound is refused before spawn.

A read at offset zero starts or collects one fresh read job. While it is
pending, it returns Busy, never a cached value presented as current. Retry to
collect the fresh value. Successful collection snapshots bytes for that handle's
subsequent offsets, so one multi-chunk read cannot mix clipboard values. Other
explicit jobs remain independent. An abandoned legacy read retains at most its
one bounded result until collected or the Client ends.

In-memory synchronous Clip bindings remain available for portable fixtures; the
desktop assembly always injects the asynchronous process-backed binding. Full
local checks use file-backed wl-copy/wl-paste fixtures and explicitly exclude
desktop compositor clipboard qualification. The blocked-tool role checks real
process retirement, notification and editing latency separately.
