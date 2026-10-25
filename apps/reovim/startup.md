# Startup observations

`REOVIM_STARTUP_TRACE=1` enables the bare editor's startup recorder.
It changes no initialization policy. It is off by default; portable hooks
read no clock when unbound. Composition owns the clock and capture.

The recorder keeps at most 128 spans, nested at most 16 deep, with ASCII
phase/module labels of at most 64 bytes. Labels contain no source text or
native paths. Wall time uses Linux `CLOCK_MONOTONIC`; CPU time uses the same
thread's CPU clock. The former is comparable to a local collector on the
same boot. Clock failure, capacity exhaustion and invalid nesting/labels
invalidate capture. Missing time is never reported as measured zero.

The read-only `/self/startup` Resource returns `Busy` until the first
successful ANSI flush. It then retains an immutable text snapshot. Export
and formatting happen only on a later read, outside the first-frame path.
There is no startup trace file, stderr output or additional diagnostic log.
The ordinary diagnostic stream still owns operational failures.

The format begins `startup 1 STATUS`; only `complete` is a usable capture.
`observer WALL CPU` reports nanoseconds spent inside mark bodies, including
clock reads within their bracket. It excludes dispatch, name preparation
and the final clock's return tail: the off/on experiment measures their
combined cost. `retained_bytes N` is the fixed capture allocation, excluding
TLS/allocator and snapshot rendering overhead.

Each remaining row is:

```text
span ID PARENT PHASE WALL_START CPU_START WALL_END CPU_END
```

IDs start at one; zero means no parent. Parents are actual synchronous
nesting, not a timestamp join. An unfinished endpoint is `-`. Raw inclusive
durations include nested work and probe cost; exclusive duration subtracts
immediate children only. Labels without a phase prefix identify Client
Module loads. Kernel construction/start, Fipe parsing/metadata/imports,
Vim init, TUI setup and frame/handoff have explicit phase labels.

`scripts/startup-perf.py BINARY ARTIFACT-DIR --pristine BASE-BINARY` performs
50 whole starts per variant, rotating pristine/off/on order. It keeps every
attempt, failed captures, source/configuration, binary provenance, terminal
bytes and raw phase data. Only after a first frame does CLI read the cell.
A shared 16-byte launch anchor records monotonic wall/thread CPU immediately
before `execve`; its clock/packing cost is calibrated separately. The fixture
is a two-line plain file, 80x24 PTY, empty user configuration and ordinary
syntax/theme/module setup. Module/parser selection comes from the recorded
environment. Binaries and syntax inputs are read for provenance first;
there is no cold-disk claim and no sample is discarded. This endpoint
excludes shell/tmux startup and is distinct from
the smoke script's tmux-inclusive 50 ms check.

Collector success means complete functional data; over-50-ms attempts remain
visible separately. It does not replace the smoke budget check.

The collector reports process-to-main-observer time and phase wall/CPU
p50/p95/p99/max. With 50 samples, nearest-rank p99 is the observed maximum.
The signed handoff-observer-to-reader difference can be negative: the reader
may run before the writer timestamps return from flush. It is not exact
physical display latency. Never silently subtract estimated probe overhead.

`--development` runs one functional off/on cycle and is not performance
evidence. Qualification and attribution use the lead's quiet-home runs.
Initialization changes require separate agreement after those measurements.

The terminal app holds Vim initialization through its first successful flush,
then runs bundled and captured user Fipe init before polling terminal keys.
No key is consumed before both install their bindings. The assembly-only
`Editor::hold_init` gate has no Plugin/tree operation; other assemblies retain
first-view init. Held views neither read the keyboard nor step effects.
Keys already admitted retain their keyboard stream position. Bytes arriving
during synchronous init remain in the existing tty handoff, then use the
ordinary input path in order. Init errors/quit return before terminal polling.

That first frame shows built-in theme/options. Visible user changes repaint
through the next `Changed` step; bind-only defaults need no forced repaint.
An initial directory still initializes Vim on its first later view.
The startup snapshot ends at the first flush, so it excludes deferred init.

`--early-key` additionally injects `iX` into a raw PTY immediately after fork
and retains the injection timestamp, its signed offset from exec, and the
first frame showing `Xone`. `key_from_exec_ns` measures launch-to-key-result;
`key_latency_ns` starts at the actual injection, not an assumed zero offset.
It reports both first frame and edited frame, even when they coincide.
Early injection can precede exec slightly; retain its offset in comparisons.
The explicit Kitty Escape used to quit keeps adjacent `:` unambiguous.

The [hosted terminal input owner](../../host/os/terminal.md) continuously
decodes while init blocks; its bounded handoff preserves observed Escape
timing independently of the main thread. That contract also owns pressure,
terminal lifecycle and the limits of arrival-time observation.
