# Granted host processes

The Experimental operation table is [Interface
process](../../kernel/interface/src/process.rs). Native
[Service](src/process.rs) implements it; no Kernel opcode, ABI slot, wire field
or global spawn Resource is added. Composition supplies separate services to
each Kernel Module and Client consumer. A request chooses a program grant key,
never its own caller identity. These grants control normal calls; native
in-process code is not memory-sandboxed.

A Program grant fixes executable, canonical directory roots, initial allowlisted
environment, override keys and lifetime policy. It also selects capture or
native discard for stdout and stderr; noncaptured reads return EOF. The child
inherits no other environment, terminal or stdio. Requests use raw native
argument/path bytes and an explicit cwd; NUL is invalid. There is no shell
expansion, command-string parsing or implicit program lookup. Composition
resolves and grants an absolute executable path. A missing
program/directory/environment grant is Denied.

Requests allow at most 256 arguments, 4,096 bytes each, 64 environment pairs,
255-byte keys, 4,096-byte values, 4,096-byte cwd and 65,536 total
argument/environment/path bytes. The captured grant metadata has a separate
65,536-byte bound and the same per-field limits. Environment keys cannot contain
`=`. The grant's nonzero deadline is a maximum and default; a request may
shorten it. A zero grant permits a request deadline or unlimited lifetime.

Spawn admits one shared host job and returns before native spawn. Native
spawn/canonicalization failure arrives in Status. The worker owns Child and its
process group, nonblocking pipes and bounded queues; it never receives
Kernel/Client contexts. No owner operation, cancellation or Drop joins a worker
or waits on a child. At most 64 process observers remain admitted, including
retired workers with undrained output, each reserving 512 KiB. Workers also use
the shared 64-job/64-MiB host admission.

A single adapter-owned spawner thread lives for the host process. Its queue
is bounded to 64 commands and shares each request's retained admission.
Per-process jobs own I/O and reaping; transient requesting threads do not
become native parents. Linux sets PR_SET_PDEATHSIG(SIGKILL) in the child's
pre-exec hook and rechecks getppid to cover the fork/death race. The hook
performs only syscalls and raw error construction. An abrupt host exit
therefore terminates its owned child without relying on worker destructors.
Intentional forked daemon side effects retain their native lifetime.

The process backend is currently Linux-only. Other backends answer
Unsupported until they provide owner-death protection; Windows needs Job
Objects with kill-on-close. This is host authorization, not a process
containment sandbox. The portable Interface and empty binding remain usable.

Each stdin/stdout/stderr queue holds at most 65,536 bytes. One accepted stdin
write is at most that size; false consumes nothing, and EOF is ordered after
accepted writes. Backpressure never truncates output or prevents
cancellation/deadline handling. Reads distinguish Pending, Data and EOF.
Individual reads require 1..65,536 bytes. The worker wakes the existing latched
host notifier when output arrives, write space recovers or a terminal outcome
becomes available. Input retains priority.

Status retains Running, Exited(code), Signalled(signal) or Failed(cause).
Nonzero exit is data, not an invented I/O failure. Exit makes new stdin
operations Gone. Buffered output remains drainable and then returns EOF;
retained wait status remains readable until observer release. A confirmed exit
ends the lifetime deadline; undrained completed output remains retained under
backpressure rather than being discarded by a later timeout. Native I/O failure
is reported by reads even if exit status was already observed. Cancel and Drop
request group termination and child reaping on the worker while the child is
running. After reaping, cancellation releases retained streams without
signalling a group id that might have been reused. Successful exit does not undo
intentionally daemonized side effects such as a clipboard server. A child that
never exits cannot retain an uncancellable worker. Empty backend Service and the
Interface Unsupported table refuse Unsupported.
