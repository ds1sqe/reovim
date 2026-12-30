# Changelog

For old changelog, see `changelog/CHANGELOG-{version}.md`

> **Historical donor record:** this file describes the removed OS-shaped
> lineage. It is retained for provenance and is not current v0.16 conformance
> or support evidence.

## [0.16.0-dev] - Unreleased

### Added

- **Deeper hardware introspection** (#778, boot-console sub-plan 03). The
  `BootInfo` and the boot-time health-probe suite gain five more real hardware
  facts, discovered along the same static-discovery axis as sub-plan 02 (no new
  architectural seam):
  - `BootInfo` (in `kabi-platform`) grows static fields for CPU cache geometry
    (`cache_line_bytes`, `l1d_bytes`, `l1i_bytes`, `l2_bytes`), CPU affinity
    (`cpu_affinity`), memory-bus frequency (`mem_freq_hz`), and page-arena
    capacity (`heap_total_bytes`). All default to `0` ("unknown"), so the x86
    backend keeps compiling without yet discovering them.
  - The aarch64 backend reads them from real registers and firmware: cache line
    from `CTR_EL0`, L1-D/L1-I/L2 sizes from `CLIDR_EL1` + `CCSIDR_EL1` (selected
    via `CSSELR_EL1`), affinity from `MPIDR_EL1`, the SDRAM clock from mailbox
    tag `0x00030002`, and the static arena capacity from a new
    `arena::capacity()`.
  - Five new ping-pong probes (`cpu.vendor`, `cpu.cache`, `cpu.affinity`,
    `mem.freq`, `heap.total`) report them at the boot tail. `cpu.vendor` decodes
    the `MIDR_EL1` implementer byte of the existing id (no redundant field).
    Each verdict has a genuine FAIL/unknown branch — zero cache line, an
    `MPIDR_EL1[31]` RES1 bit that reads clear, a firmware that does not report
    the SDRAM clock — never a fabricated number. The boot-tail probe suite is
    now fifteen probes (thirty live health lines).

- **Runtime-discovered hardware facts + boot-time health banner** (#778,
  platform-info sub-plan 02). The kernel now learns what machine it booted on
  and reports its boot health, the way a real kernel's `dmesg` does:
  - An arch-neutral `BootInfo` (memory map + CPU id/freq/count) lives in
    `kabi-platform` and is pushed at entry through `LauncherArgs`/`Init::new`,
    so both the kernel and any arch backend share one shape without a
    kernel→arch dependency edge. The memory field is a `&'static [MemoryRange]`
    slice (a map, not a single range) so multi-range platforms (x86 E820) and
    single-range ones (the ARM mailbox) fit the same type.
  - An aarch64 discovery backend (`arch/src/sys/none_aarch64/boot_info.rs`)
    fills it from real hardware: usable RAM via mailbox tag `0x00010005`, the
    CPU id from `MIDR_EL1`, and the counter frequency from `CNTFRQ_EL0`.
  - A kernel `diagnostics` module emits, at the boot-handoff tail, a
    dmesg-style hardware banner plus **live boot-time health probes**. Ten
    probes run as two-line ping-pong — a `probing...` line, then a verdict —
    covering CPU id and core count, memory-map presence and usable RAM, a byte
    and a page heap allocation, log-ring capacity and occupancy, and timer
    frequency and monotonic advance. Each is a genuine check with a real FAIL
    branch (zero id register, empty map, refused alloc, frozen counter, …), not
    cosmetic `[ OK ]` theatre. Health lines ride the same
    `render::render_event` pipeline as the boot stages (a `health.<metric>`
    event id mapped to the `health` subsystem), so the ring and any sink render
    them identically (LOG1). Under QEMU raspi4b the banner is visible live over
    both the PL011 serial and the VNC framebuffer; `-icount shift=N` paces the
    boot ladder so the probe checklist is watchable in slow motion.

- **Live, useful bare-metal boot console** (#778, boot-console sub-plan 01).
  On the freestanding aarch64 floor (QEMU raspi4b / BCM2711) the kernel's
  boot log is now rendered live to the screen as it happens, not replayed
  after boot. Three pieces land together:
  - The freestanding `file_write` platform slot (`arch/src/platform.rs`) is
    implemented to route the standard fds (1/2) to the floor's byte sink,
    mirroring the Linux twin. The kernel's own `stderr_echo` therefore reaches
    the console during `Init::boot()` instead of being dropped at an `-ENOSYS`
    stub.
  - A **fan-out console** in the platform floor
    (`arch/src/sys/none_aarch64/console.rs`): `sys::write` for fd 1/2 now
    writes to the PL011 UART **and** to an installed framebuffer console. A
    payload opts in by installing a console (`console::install`); display-less
    payloads (the exit-code selftests) stay UART-only. The bare-metal boot
    payload no longer drains the log ring by hand — the framebuffer is fed
    live through the kernel's own machinery.
  - Boot-stage log lines are **human-readable**: `stage N/7 <verb>: <name>`
    (e.g. `stage 2/7 ok: shell config`) rather than the raw OBS1 event id.
    The enrichment lives in a single `render::render_event` that both the log
    ring and the file sink call, so the ring and any sink can never disagree
    on a line's bytes (LOG1: one renderer, one mechanism).

## The first entries of the re-foundation

- Ratified the editing-system Documentation authority and 90-rule conformance
  map. Text is a Domain, the portable Reovim Kernel has no concrete viewport,
  and TUI, CLI, and Web remain mandatory v0.16 Client Families.
- Removed the coupled OS product, system runtime, freestanding architecture,
  UAPI/KABI, and text-shaped editor implementation from the active workspace.
- Established a one-package hosted tooling baseline with fail-closed excision
  guards and an explicitly declaration-only dependency preflight. Fresh
  editing implementation proceeds through reviewed contract-owned slices.

## [0.16.0-dev] - entries kept in the root file until the alpha

### Changed
- `Documentation/` spec made self-contained: draft-version references
  (the prior v3/v4 spec-draft vocabulary) and workflow-local file
  citations removed from every normative chapter; heritage one-liners
  now cite only durable artifacts (folded RFCs, archive paths, issue
  refs). Coverage ledgers live under `Documentation/debt/`
  (`coverage-<issue>-<subject>.md`), named by the DEV1
  physical-measurement-limits clause in
  `Documentation/10-Development/01-Testing.md`.

### Added
- `arch/` bare-metal aarch64 backend and bootable selftest image (#791):
  freestanding `arch/src/sys/none_aarch64/` backend for
  `aarch64-unknown-none` (Pi 4 / QEMU `raspi4b`) realizing the wrapper
  floor over hardware — PL011 UART byte I/O, generic-timer clock
  (`REALTIME` boot-relative, no RTC), static 1 MiB page arena behind
  `mmap` (`munmap` no-op by design), WFE/SEV futex, `clone_into` →
  `EAGAIN`, semihosting `SYS_EXIT` exit channel. `sys/mod.rs`
  restructured: `wrap.rs`/`wrap_tests` cfg-gated to `target_os = "linux"`,
  `errno.rs` reclassified target-neutral, the floor `pub use` routed
  through the selected backend (`target::`), and the raw `syscall0..6`
  re-export class-gated to Linux. Bare-metal `_start` boot arm in
  `start.rs` (secondary-core park, EL2→EL1 drop, `CPACR_EL1.FPEN`
  FP/SIMD enable — the target ABI compiles with NEON and the reset value
  traps it, BSS clear, identity-map MMU + caches for LL/SC, zeroed
  argc/argv/envp); `kernel8.img` layout via a fixture-owned linker
  script (load `0x80000`, `.text.boot` first, testrt section brackets) +
  TARGET-conditional `build.rs`; `llvm-objcopy -O binary` packaging and
  a third fixture-harness execution mode
  (`ARCH_FIXTURE_TARGET=aarch64-unknown-none` +
  `ARCH_FIXTURE_RUNNER=qemu-system-aarch64`: objcopy + `-M raspi4b`
  boot, semihosting exit code, serial capture; the LOG2 panic assertion
  parses from the timestamp bracket because a shared serial console
  multiplexes runner progress and panic output onto one line).
  Spawn-dependent and process-ABI-dependent selftest cases cfg-gated to
  hosted targets (thread floor, real envp, filesystem-backed panic-line
  capture; they all remain in the hosted suites); host coverage scope
  unchanged and honest by construction (bare-metal code is cfg-excluded
  from host builds; no `coverage(off)`). Fixes the `uapi-selftest` fixture `build.rs` to skip
  the cc-driver-only `-nostartfiles` under `rust-lld` (#786 regression
  surfaced by the aarch64 cross lane).
- DEV2 E2E harness + DEV3/DEV4/DEV5 goldens — Phase 5 of #797:
  New crate `reovim-testing` at `tools/testing/` (std, new workspace member). Integration
  test `tests/e2e_exec.rs` builds the `apps/reovim` composition-root binary and drives it
  headlessly via a pipe-fed stdin (no PTY — DEV5 determinism). Three test functions:
  `dev2_dev3_dev4_e2e_smoke_exits_zero_and_frames_match_goldens` boots the composed
  launcher (kernel + text Domain + UDS listener + TUI client), drives `x` via pipe,
  captures stdout (the composed ANSI frame stream), and byte-asserts the initial frame and
  post-`x` frame against committed goldens (`tools/testing/tests/goldens/initial-frame.ansi`
  and `after-x-frame.ansi`; DEV3); extracts content bytes from the post-`x` frame and
  asserts against `after-x-buffer.bin` (DEV4 buffer-byte golden).
  `dev5_two_runs_are_byte_identical` runs the same scenario twice and asserts byte-identical
  captures (DEV5 reproducibility pin). `dev5_frame_contains_no_absolute_path_leak` verifies
  no `/`-path sequence leaks into the rendered frames (DEV5 environment-isolation pin).
  `scripts/coverage-fixtures.sh` extended: server-selftest fleet (server-selftest +
  inject-failure variant, #797 Phase 3); apps/reovim DEV2 E2E scenario under coverage
  instrumentation (`printf 'x' | LLVM_PROFILE_FILE=... reovim <sock>`). L12 doc-test sweep:
  `WIRE_MAX_FRAME_BYTES` const gains a doc-test in `notify.rs`; `Projection` struct gains
  `no_run` marker in `projection.rs`. Coverage ledger scaffold at
  `Documentation/debt/coverage-797-walking-skeleton.md` (results to be filled by the main
  session after the coverage run).

  Scope intent: the single client crate, blocking thread-per-connection
  transport, UDS-only carrier, and one-handler router are deliberate
  rule-of-three minima — each grows when its second consumer arrives
  (#778 Phases 4 and 7), not retrofits awaiting cleanup.
- Composition roots + TUI platform runtime + arch pre-exit seam — Phase 4 of #797:
  New crate `reovim-platform-tui` at `ext/client/platforms/tui/` (`#![no_std]`,
  `Category::ClientExt`, new workspace member). Modules: `carrier` (UDS client connect
  + framed handshake `Hello→HelloAck→Attach→AttachAck`, `recv_notify_frame`, `send_input`),
  `frame` (`compose_ansi_frame` — `ESC[2J ESC[H <content> ESC[1;<col>H` from projection
  wire bytes), `input` (`encode_raw_input_list`, `is_forwardable`), `paint` (`run(RunArgs)`
  entry: register terminal-restore pre-exit hook, enter raw mode, connect to server,
  drive the paint loop). DEV2-compatible: `RawMode::enter(0)` returns `ENOTTY` on a pipe
  and `run` continues without raw mode (headless smoke path). L12 sibling tests in
  `carrier_tests.rs` and `frame_tests.rs`.
  Composition roots under a nested `apps/` workspace (mirrors `arch/tests/fixtures/`
  isolation pattern to prevent `runtime` feature unification into parent workspace libtest
  builds): `apps/server/` (`reovim-server` bin: `Init::boot` + register text Domain +
  `setup_session` + `start_listener` + `park_forever` via FUTEX_WAIT) and `apps/reovim/`
  (`reovim` launcher bin: in-process UDS composition — server runtime on background thread,
  TUI client on main thread over the real UDS socket; fork/exec deferred until `execve`
  enters the arch floor). `apps/` added to main workspace `exclude`; `apps/Cargo.toml`
  mirrors the fixture workspace pattern. Composition catalog
  (`tools/depgraph-probes/composition-edges.toml`) populated with all required `[[edge]]`
  entries for `reovim-server` (5 edges) and `reovim` (6 edges), resolving the
  `TODO(#778)` in the catalog header (DAG3 / 1.2 §7).
  Fifth arch pre-exit seam (gap-7): `set_pre_exit_hook(fn())` write-once `AtomicUsize`
  in `arch/src/panic.rs`, invoked by the panic handler BEFORE rendering the LOG2 line so
  the terminal is in cooked mode when the panic line is written. The TUI `run()` registers
  `restore_terminal_on_panic` as the pre-exit hook before entering raw mode (RAII
  equivalent for the panic path). Three new sibling tests in `panic_tests.rs`:
  write-once enforcement, unset-returns-None, fires-before-output ordering.

- `server/lib/server` framed-protocol server runtime — Phase 3 of #797:
  New crate `reovim-server-rt` at `server/lib/server/` (`#![no_std]`, new workspace member).
  Modules: `listener` (UDS bind + thread-per-connection accept loop, pin-1), `carrier`
  (framed read→decode→dispatch→encode→write loop), `conn` (`ConnState` + `ConnPhase`
  lifecycle machine), `notify` (`push_projection` — encodes a `Projection` and sends it as
  `AttachEvent::Projection` tag 0x0304), `error` (`RuntimeError` typed enum — six variants).
  SP9.1 handshake: first frame MUST be `Hello`; replies `HelloAck` (protocol major 1 only)
  or `Reject{IncompatibleApi}`. SP1 enforced: second `Attach` on one connection returns
  `Reject{Conflict}`. SP12 notify stream: after `AttachAck` and after each `SendInput`
  dispatch the server pushes `AttachEvent::Projection` with `correlation_id == 0`.
  Boot stage 6 wiring (gap-2): stage 6 in `kernel/src/boot.rs` stays a structural stub;
  the composition root calls `start_listener` AFTER `Init::boot` returns, keeping the
  `ServerKernel → ServerRuntime` dep direction illegal (kernel crate has no dep on this
  crate). The protocol-state machine (`ProtocolState`) and all message codecs come from
  `uapi/protocol`; that crate gains zero changes (L11 purity). L12 unit tests in sibling
  `*_tests.rs` files (`error_tests`, `conn_tests`, `carrier_tests`, `notify_tests`,
  `listener_tests`).

- `server/lib/kernel` + `ext/server/domain/text` walking-skeleton kernel growth — Phase 2 of #797:
  `DomainRouter` SUBSET: `DomainId(NonZeroU32)` (niche-optimized), `OnRawInputHandler` and
  `RenderProjector` trait objects, `intern_named` / `register_handler` / `register_projector`
  methods (one handler + one projector slot; multi-Domain bands deferred to the third concrete
  consumer per rule-of-three). `Session` + `SessionState`: per-session `Bytes` buffer, `usize`
  cursor, single-entry focus chain `[FocusEntry::Resolved(root)]` (walking-skeleton subset;
  `Pending` variant deferred to Phase 4). `Projection` + `ProjectionSpan`: one-span cursor
  marker, `encode` / `decode` for the wire format (4×`u32 LE` header + content bytes); no
  overlays or multi-span in this subset. `Kernel` gains `session: Shared<Session>` and
  `domain_router: Shared<RwLock<DomainRouter>>` fields; new methods `register_domain`,
  `setup_session`, `dispatch_input` implement the CC14 snapshot-under-lock dispatch shape
  (snapshot state, drop lock, invoke handler, re-lock apply, invoke projector). New workspace
  member `ext/server/domain/text`: `TextHandler` (printable ASCII insert, backspace/DEL,
  Ctrl-B/F and `\x1b[D/C` cursor movement) and `TextProjector` (emits full-buffer one-span
  `Projection`); crate has no reverse dep on `reovim-kernel` at runtime (core/ext boundary
  maintained). Spec amendments: `Documentation/04-Domain-Substrate/01-Domain.md` and
  `02-Domain-Tree.md` gain walking-skeleton subset notes permitting single-Domain realizations;
  `Documentation/05-View/03-Projections.md` resolves push-vs-pull open item (push) and adds
  minimal-Projection subset note. L12 unit tests in sibling `router_tests.rs`,
  `session_tests.rs`, `projection_tests.rs`, `handler_tests.rs`, `projector_tests.rs`.
  Phase 2 integration smoke in `kernel-selftest/src/domain_smoke.rs` (lives in the fixture
  bin, not the kernel rlib, to respect the core/ext boundary): boots kernel, registers text
  Domain, attaches session, drives `dispatch_input` with `"hi"` and backspace, asserts
  `Projection` bytes match fixture. The Domain contract surface — `DomainId`, `BufferId`,
  `WindowId`, `OnRawInputHandler`, `RenderProjector`, `Projection`, `ProjectionSpan`,
  `ProjectionDecodeError` — lives in a new contract-tier crate `reovim-subsys-domain` at
  `server/lib/subsys/domain` (per DAG2): both the kernel and `reovim-domain-text` depend on
  it, so `reovim-domain-text` no longer depends on `reovim-kernel`; the kernel re-exports the
  moved types at their historical `router`/`projection`/`session` paths and retains the
  `DomainRouter` registration mechanics.
- `arch` UDS + raw-termios floor (#797 Phase 1): per-target socket and ioctl
  syscall numbers added to `sys/linux_x86_64/raw.rs` and
  `sys/linux_aarch64/raw.rs` (verified against kernel UAPI headers, not libc).
  Kernel-ABI structs `SockaddrUn` and `Termios` in `arch/src/sys/net.rs` and
  `arch/src/sys/term.rs`. Wrap-level fallible wrappers `socket`, `bind`,
  `listen`, `accept`, `connect`, `ioctl`, `unlinkat`, `unix_stream_socket`
  added to `sys/wrap.rs`, all routing through the existing `syscallN`
  primitives (no new asm). New errno constants `EADDRINUSE`, `ECONNREFUSED`,
  `EOPNOTSUPP`, `ENOTTY`. Safe `arch::net::{UnixListener, UnixStream}` and
  `arch::term::RawMode` RAII guard over `TCGETS`/`TCSETS`. Full L12 test
  coverage in sibling `*_tests.rs` files plus an integration smoke fixture bin
  (`arch-fixture-net-smoke`) that binds a UDS listener, spawns an accept
  thread, connects and echo-tests a 16-byte frame-sized payload round-trip, and
  exits 0 — proving the blocking thread-per-connection carrier primitive
  composes end-to-end on the real floor.
- `server/lib/kernel` selftest runner wiring + fixture exec harness + L12 doc-tests — Phase 5 of #796:
  `server/lib/kernel/tests/fixtures/` gains two panic-path fixture bins (`kernel-panic-halt`,
  `kernel-panic-recover`) that boot the kernel via `Init::new(LauncherArgs{disposition:Halt/Recover,..)}.boot()`,
  open a LOG7 sink file from argv[1] via raw arch syscalls, call `set_flush_fd`, emit a few DS12 events
  through `kernel.event_bus` to populate the ring/flush buffer, then panic. The arch panic handler
  flushes the ring's LOG2 lines + the panic line to the sink file and exits 70 (Halt) or 75 (Recover).
  `server/lib/kernel/tests/fixtures_exec.rs` (std libtest integration harness, mirrors
  `arch/tests/fixtures_exec.rs`) builds each fixture via the nested workspace manifest, execs it,
  and asserts: exit code matches the configured disposition; flushed file contains at least one LOG2
  line (ring had content); the panic line parses against the LOG2 §2 grammar (emitter=kernel,
  address=panic, message substring match — not exact bytes, the timestamp varies per run); a grep-assert
  confirms no `catch_unwind` in `server/lib/kernel/src/` (DAG6/AB12). State-record AC (c) is covered
  in-process by `init_tests.rs` via `last_panic_record()`; that hook stores to an `AtomicU32` that
  exits with the process and cannot be observed out-of-process. Selftest round-trip: `kernel_selftest_all_pass_exits_zero`
  and `kernel_selftest_inject_failure_exits_nonzero` guard the shared-artifact hazard with a
  `selftest_lock()` spanning build + exec. `scripts/coverage-fixtures.sh` extended to build and run
  the kernel fixture fleet (`kernel-selftest`, `kernel-panic-halt`, `kernel-panic-recover`, and the
  `kernel-selftest inject-failure` variant) under coverage instrumentation so their profraws land in
  the merge. Doc-test additions: `SUBSCRIBER_CAPACITY` (runnable one-liner); `sink::reset_for_test`
  and `sink::inject_fd_for_test` (no_run with selftest-gated reason). `check-test-layout.sh` path-
  agnostic scan already covers `server/lib/kernel/` (the `server/` tree is in SEARCH_DIRS).

  Coverage closure (DEV1, 10.1 §2): 100% functions, 99.20% lines, 99.04%
  regions on the kernel fixture fleet; zero compound-condition sites so
  MC/DC condition coverage is vacuously complete. Closure mechanisms: the
  arch alloc-fault seam widened to `pub` (`reovim_arch::alloc::fault`,
  kernel is its second consumer), capacity-boundary brute-force sweeps for
  `Bytes` write-site error arms, a per-stage failure-injection sweep, and
  a selftest-gated small-capacity entry for the flush mirror's overflow
  branches. The 7 remaining regions (selftest-unreachable seam-registration
  production arms; fd > `i32::MAX` kernel-contract guard) are individually
  classified in `Documentation/debt/coverage-796-kernel-boot-core.md`.
- `server/lib/kernel` arch panic-seam registration + panic-mirror region — Phase 4 of #796:
  `log/flush.rs`: a 1 MiB `static mut` BSS byte region (demand-paged, no allocator) kept
  current at every ring append (`update_after_push` called from `LogRing::push_event` after
  the ring lock releases); atomic length cursor written with `Release` after bytes are placed
  so the `ring_tail` provider loads with `Acquire` and returns the valid prefix — no
  allocation, no lock in the panic handler (§9.1 Release/Acquire discipline). Overflow
  compaction calls `compact_into_buf` to restart from live ring contents; whole LOG2 lines
  only (no partial lines at boundaries). `Init::boot` registers three arch panic-seam hooks
  in boot stage 0: `set_ring_tail_provider(flush::ring_tail)`, `set_state_record_hook`
  (boot-core stub storing `PanicRecord` into an `AtomicU32` slot readable under `selftest`),
  and `set_disposition` from `LauncherArgs` (gap-4: spec default `Recover` when absent).
  `set_flush_fd` is registered by `FileSink::open_and_subscribe` at sink-open time (the fd
  does not exist at boot; the write-once contract prevents a second registration). A second
  boot in the same process returns `BootError::SeamRegistration` in production; under
  `selftest` `AlreadySet` is accepted silently (process-global arch statics shared across
  the single-process no_std runner). `unsafe` surface: one `static mut` byte array +
  `&raw mut` writes per arch convention; one `#![allow(unsafe_code)]` on `flush.rs`; zero
  new `unsafe` elsewhere in the kernel crate. Sibling `flush_tests.rs` covers initial
  empty state, append discipline, cursor monotonicity, byte-compare against ring, direct
  compaction with a small capacity bound, all four `PanicRecord` combinations, and the
  second-boot-ok selftest rule.

- `server/lib/kernel` log ring, LOG2 renderer, LOG7 file sink — Phase 3 of #796:
  `LogRing` over `arch::ds::Ring<LogEntry>` allocated in boot stage 0 before any
  event (LOG6 pre-sink capture); the bus holds the ring directly as its
  always-present built-in subscriber (`Shared<LogRing>`, written once during
  single-threaded boot — LOG1: one rendering, no second pipeline, no `unsafe`
  in the kernel crate). `render_line` produces byte-deterministic LOG2
  canonical lines per 9.5 §2 grammar with right-aligned-5 seconds and zero-padded-6
  micros, all 6 instance-address variants, and embedded-`\n` escaping. `FileSink`
  (process-global const-initialized state; one sink per kernel this flight)
  opens `<state-dir>/reovim.log` with `O_APPEND | O_CREAT`, replays the ring head on
  open so the file contains the full boot sequence (LOG8), then writes every subsequent
  DS12 event as a LOG2 line; a write failure closes the sink first and then emits one
  `log.sink.fail` (LOG7 non-blocking contract — re-entrant emit is CC6-safe and the
  closed sink ignores it). Early-boot stderr echo gated on sink-open + headless
  posture (LOG8). `arch::ds::Ring<T>` gains explicit `Send + Sync`
  impls (following `Seq<T>` pattern) so `Mutex<Ring<LogEntry>>` compiles. `Kernel`
  gains `log_ring: Shared<LogRing>`; `Init::boot` wires ring → bus built-in before
  stages 1..7. Sibling `*_tests.rs` (LOG2 golden byte-comparison, LOG6 oldest-first
  eviction, LOG1 1:1 invariant, `log.sink.fail` on forced write failure, LOG8 gate,
  full `Init::boot` + sink integration smoke byte-matching file vs ring).

- `server/lib/kernel` DS12 event bus + boot-stage events — Phase 2 of #796:
  `DS12Event` realizing the 9.4 §1 schema view in `no_std` types (9.4 §1
  schema-view note; `BootClock`-derived timestamps, fixed structured field
  set), `DS12EventBus` with CC6 clone-then-invoke fan-out (subscriber list
  copied under the arch `RwLock` read lock, callbacks invoked lock-free —
  re-subscribe during a callback cannot deadlock), registration-order
  delivery, spec-default capacity 64 (9.4 §7) enforced at `subscribe` with
  a typed `SubscribeError`, and a built-in LOG1 slot for the Phase 3 log
  ring. Boot-stage driver emits `boot.stage.{start,ok,fail}` (OBS1) for
  stages 1..7 through `Init::boot`; a failing stage emits `fail` and aborts
  boot (no later stage runs, no `Kernel` is constructed); correlation IDs
  omitted per the OBS2 early-bootstrap exemption. `kernel-selftest` fixture
  bin (nested workspace mirroring `arch/tests/fixtures/`) runs the kernel
  `*_tests.rs` suite on the arch no_std runner: 200 tests green, inject-
  failure variant exits 70.
- `server/lib/kernel` boot-core scaffold — Phase 1 of #796 (#778 Phase 2):
  `reovim-kernel` crate at `server/lib/kernel`, `#![no_std]` over `arch/` +
  `uapi/abi` (L9/DAG5 + L10/DAG6). `Init`/`Kernel` typestate (LF13): `Init`
  is the sole boot actor; `Init::boot` is the only `Kernel` constructor; using
  `Init` after `boot()` is a compile error (moved value). `BootClock` captures
  the `CLOCK_MONOTONIC` zero and `CLOCK_REALTIME` wall-clock anchor at stage 0
  (7.5 §4). Boot stages 0..7 scaffolded as structural stubs (2.2 §1 stub rule:
  stages 1..6 hold their ordering position and emit no events yet; DS12 bus
  lands in Phase 2). `Kernel` boot-core subset (2.1 §3 note): `abi`
  (`Shared<KernelAbi>`) and `boot_anchor` realized; all deferred fields carry
  `()` placeholders per the rule-of-three (no registry type before its
  walking-skeleton consumer). `reovim-kernel` registered in the depgraph
  category table (`ServerKernel`, exact path `server/lib/kernel`) with
  `ServerKernel → Foundation` allowed edges (DAG5/DAG6 green). Sibling test
  files (`*_tests.rs`) and crate-level doc-tests on every `pub` item follow the
  L12 convention.

- `arch/` aarch64-linux platform floor (#790): per-target backend
  structure under `arch/src/sys/` (`linux_x86_64/` and `linux_aarch64/`,
  each with `raw.rs` asm + syscall-number table + fused `clone_into`
  trampoline; the aarch64 backend also carries a `getauxval` stub);
  `errno.rs`/`wrap.rs` stay at the `sys/` level as shared Linux-kernel-ABI
  family code; `arch/src/sys/mod.rs` cfg-selects the active backend and
  emits a `compile_error!` fallback for unsupported targets; per-target
  `_start` entry arms in `arch/src/start.rs`; cross-target fixture
  harness env contract (`ARCH_FIXTURE_TARGET` + `ARCH_FIXTURE_RUNNER` on
  `arch/tests/fixtures_exec.rs`, native default unchanged); asm-confinement
  source-grep probe added to `lib/depgraph/tests/dag6_conformance.rs`
  enforcing that every `asm!`/`naked_asm!` token in `arch/src/` is confined
  to `arch/src/sys/<target>/` or `arch/src/start.rs`.
- `uapi/abi` frozen `#[repr(C)]` type catalog (#786 Phase 1): the 6.3/6.2/6.4
  ABI type catalog as a `#![no_std]` core-only crate (`reovim-uapi-abi`);
  zero dependencies (L9/DAG5); every type mirrors its spec section with a
  doc comment and doc-test (L12.2).  Workspace members added for all four
  uapi crates (`uapi/abi`, `uapi/protocol`, `uapi/module-macros`,
  `uapi/driver-macros`).  Foundation sub-DAG grants table added to
  `lib/depgraph` (`uapi/protocol → uapi/abi`).  `CHANGELOG.md` entry.
- `uapi/protocol` sans-IO framed-protocol codec and message inventory
  (#786 Phase 2): the deterministic byte codec (`Encoder`/`Decoder` over
  caller buffers, §6), the 36 hand-written message structs (§7) with the
  `encode`/`decode`/`encoded_size` triple (SP13) and borrowing decoded views
  (SP17), zero-copy list views (`StrList`/`RawInputList`/`DomainEntryList`/
  `CarrierList`), frame assembly with the SP10 `wire-max-frame-bytes` cap
  check, and the pure `Send + 'static` handshake/correlation/unknown-tag state
  machine (§10).  `#![no_std]`, no-alloc, no `arch/` edge; every `pub` item
  carries a doc-test.
- L9-clean declare macros for module and driver vtable exports (#786 Phase 4):
  `reovim-uapi-module-macros` (`declare_module!`, `declare_module_client!`) and
  `reovim-uapi-driver-macros` (`declare_driver_server!`, `declare_driver_client!`,
  `declare_capability_client!`, `declare_domain_server!`, `declare_provider_server!`,
  `declare_stream_scheme!`) implemented as `macro_rules!` in `#![no_std]`
  ordinary lib crates (NOT `proc-macro = true`; `syn`/`quote`/`proc-macro2`
  are absent per L9/DAG5). AB12 disposition shape: no `catch_unwind` anywhere;
  panics in vtable slots reach the `arch/`-owned handler under `panic = "abort"`
  directly. Textual-path discipline: macros emit `::reovim_uapi_abi::*` tokens;
  the macro crates have zero shipped deps (DAG5). `[dev-dependencies]` on
  `reovim-uapi-abi` added to both Cargo.toml files for doc-test compilation
  (test-only; shipped dep graph unaffected). Each macro exports the 6.2 §2
  canonical symbol (`REOVIM_MODULE_SERVER_VTABLE`, `REOVIM_DRIVER_SERVER_VTABLE`,
  etc.) as a `#[unsafe(no_mangle)] pub static` with a scoped `#[allow(unsafe_code)]`
  and a SAFETY comment citing the FFI export seam.
- uapi no_std selftest runner migration (#786 Phase 5): all uapi test bodies
  migrated to the arch `testrt` no_std selftest runner in a new
  `uapi-selftest` bin added to the existing `arch/tests/fixtures` nested
  workspace.  Test groups: `layout_goldens` (all ABI size/offset/align
  assertions), `codec_goldens` (57-byte Hello golden + all 37 message
  round-trips + full failure-mode suite), `cf5_crosscheck` (§7 inventory
  parity, std-free linear uniqueness check), `macro_smoke` (vtable header
  kind/size_of_self for all four macro variants).  Two exec tests added to
  `arch/tests/fixtures_exec.rs` (all-pass exit-0, inject-failure exit-70).
  `uapi-selftest` added to `scripts/coverage-fixtures.sh` fleet so its
  profraw lands in the merge.  Ledger created at
  `Documentation/debt/coverage-786-uapi-foundation.md` (no
  physical-limit claims; genuine 100% MC/DC expected for pure
  computation).  Existing libtest integration tests in `uapi/*/tests/`
  remain as bootstrap-state-1 mirrors.
- Golden-test apparatus for frozen uapi surfaces (#786 Phase 3): ABI layout
  goldens (`uapi/abi/tests/layout_goldens.rs`) asserting `size_of`,
  `align_of`, and `offset_of` for every 6.3/6.2/6.4 catalog type against the
  spec values (mechanism: `core::mem::offset_of!`, stable since Rust 1.77,
  gap-4 pin); codec round-trip goldens (`uapi/protocol/tests/codec_goldens.rs`)
  including the permanent 57-byte Hello frame golden (§"worked frame", SP13)
  and a round-trip + determinism check for all 37 §7 message types, plus a
  full failure-mode suite (truncated frames, bad bool, non-UTF-8 str, over-cap
  encode, body_len over cap, out-of-range Reject.code → Generic, unknown tag
  state-machine transitions); CF5 inventory cross-check
  (`uapi/protocol/tests/cf5_crosscheck.rs`) asserting count=37, every tag
  value, and direction class against the §7 table encoded as a static golden;
  L11 purity probe (`lib/depgraph/src/lib.rs` + `lib/depgraph/tests/uapi_purity.rs`)
  asserting `uapi/protocol` source imports nothing outside `core` and
  `reovim_uapi_abi`, with negative fixtures for `arch`, `std`, and `alloc`
  imports, a cfg(test) exemption control, and a positive control over the
  real source tree.
- `arch/` + `lib/depgraph/` doc-test coverage (#785 Phase 6): every `pub`
  item in `arch/` and `lib/depgraph/` now carries a runnable doc-test
  exercising its primary contract; runtime-gated items (`_start`, `entry!`,
  `mem.rs` intrinsics, `profiler.rs`) and `testrt` items use `ignore`
  fences; process-terminating and write-once process-global items use
  `no_run`; `TomlDoc`, `TomlValue`, `parse_text`, `parse_file`, `classify`,
  `run_probe`, and all `has_*`/`strip_*` helpers carry in-memory runnable
  examples; L12 test conventions (sibling `*_tests.rs` layout +
  doc-tests on every `pub` item) enforced by
  `scripts/check-test-layout.sh` and `cargo test --doc` in
  `scripts/check.sh`.
- `arch/` 100% MC/DC coverage closure (#785 Phase 5): DEV1 restructures
  removing structurally-unreachable branches (`class_for` dead-None tail →
  scan-N-1-return-last; post-noreturn `exit_group`/`exit` spin loops →
  `unreachable_unchecked` with kernel-ABI SAFETY; `render_panic_message`
  `location()` None arm → `unwrap_unchecked` citing the Rust Reference
  guarantee); selftest seam `spawn_with_clone_flags` (gated `selftest`)
  forcing the clone-Err teardown path via CLONE_THREAD without CLONE_SIGHAND
  (EINVAL); new test files `mem_tests.rs` (memset/memcpy/memmove/memcmp/bcmp
  coverage, both memmove branches), `start_tests.rs` (env_block null-ENVP
  arm), `profiler_tests.rs` (write_all/write_padding/profile_path helper
  coverage, gated `arch_coverage`), `testrt_tests.rs` (current_test None arm,
  write_all Err arm, check unknown-label path); extended tests in all existing
  `*_tests.rs` files covering ring head-wrap pop, rwlock FUTEX_WAIT contention,
  condvar multi-iteration wait, map backward-shift stay arm, thread
  is_finished ctid-0 branch, clone-Err teardown, and panic write_all Err arm;
  remaining OOM `?`-propagation Err branches (seq/bytes/ring/map/shared alloc
  failure arms) and mprotect-failure arm ledgered in
  `Documentation/debt/coverage-785-platform-floor.md` (not forceable
  in-process without RLIMIT_AS).
- `arch/` no_std test runner + minimal profiler runtime (#785 Phase 5):
  an in-repo libtest-free test runner (`arch::testrt`) with declarative
  `arch_test!` registration via a `#[used]` link-section distributed slice
  (no central list), raw `write`-to-fd progress reporting, and a fail-fast
  failure model (a failing test panics; the arch panic handler exits the
  halt code, so the process exit code is the pass/fail signal) that names
  the failing test via a published current-test name; an arch-owned LLVM
  coverage profiler runtime (`arch::profiler`, gated `arch_coverage`)
  defining `__llvm_profile_runtime` + `__llvm_profile_write_file` that
  walks the `__llvm_prf_{data,cnts,bits,names}` ELF sections and serializes
  a raw-profile file via arch syscalls, reading `LLVM_PROFILE_FILE` from the
  captured envp (the toolchain's compiler-rt runtime needs ~38 libc symbols
  a no_std bin cannot satisfy), with the profraw version read from the
  toolchain's `__llvm_profile_get_version` rather than hardcoded; a public
  `Instant::from_timespec` constructor and an `env_block` env accessor on
  the entry path; the `time.rs` test suite migrated onto the runner as the
  pilot (L12 layout), exec'd by integration tests asserting exit 0 on
  all-pass and the halt code on a deliberately-failing variant; and the
  bulk L12 migration: ALL inline `#[cfg(test)]` blocks removed from every
  arch impl file; per-module sibling `*_tests.rs` files compiled into the
  lib under the `selftest` feature (bin enables both `runtime` + `selftest`);
  `arch-testrt-pilot` renamed to `arch-selftest` and extended to run the full
  arch suite (ds, sys, sync, thread, time, panic modules); `read` syscall
  (nr 0) added with success- and failure-path coverage; `reset_registry()`
  discipline (called at end of each panic test); file-based output capture
  replacing `pipe()`/`std::fs::File`; no `testutil::serial()` (runner is
  single-threaded sequential); `std::sync::Arc`→`Shared`, `std::vec::Vec`→
  `Seq`, `std::thread::spawn`→`crate::thread::spawn`, sleep→bounded spin;
  and `scripts/coverage-fixtures.sh` documenting the instrumented build
  (`-C instrument-coverage -Z no-profiler-runtime --cfg arch_coverage`).
- `arch/` process entry + AB12 panic handler (#785): naked `_start`
  (`#![no_main]` bins via the `arch::entry!` macro) that unpacks
  argc/argv/envp and `exit_group`s the shim's return code, with an
  instrumentation-gated `__llvm_profile_write_file` exit shim (`--cfg
  arch_coverage`) so exec'd no_std fixtures emit coverage profraw; a
  `#[panic_handler]` (gated behind the `runtime` feature) rendering the
  panic as a LOG2 kernel-emitter line (9.5 §2), performing the final
  flush to a registered fd ahead of the line (9.5 §9.1), firing the
  state-record hook, and exiting per disposition (recover→75
  `EX_TEMPFAIL`, halt→70 `EX_SOFTWARE`; 6.2 §5.1); the four write-once
  hook seam (`set_flush_fd`/`set_ring_tail_provider`/`set_state_record_hook`/
  `set_disposition`, Release/Acquire, `Err(AlreadySet)` on re-register;
  6.2 §5.2); the AB13 cleanup-panic marker recording `rollback = failed`;
  and `#![no_std] #![no_main]` fixture bins (charter smoke + halt/recover/
  AB13 panic paths) exec'd by integration tests asserting exit codes and
  LOG2-grammar-parsed lines. Adds the `O_WRONLY`/`O_CREAT`/`O_TRUNC`
  `openat` flags to the syscall floor.
- `arch/` sync, thread, and clock floor (#785): futex-backed `Mutex`
  (three-state lock word), `RwLock` (single-word writer-flag + reader-count
  protocol), and `Condvar` (sequence-number wait closing the missed-wake
  window), all implementing the normative arch sync-primitive ordering
  contract (2.3 §1.1) with no poisoning under `panic = "abort"`;
  `clone`-based `spawn`/`JoinHandle` over an mmap stack with a `PROT_NONE`
  guard page, a `CLONE_CHILD_CLEARTID` futex join word, and joiner-owned
  teardown (TLS-free, join-only); `Instant`/`monotonic`/`realtime` clocks
  over `clock_gettime` (the LOG2 timestamp source). Adds the `mprotect` (nr
  10) and `exit` (nr 60, thread-only) syscalls to the floor.
- v0.16 workspace scaffold: sovereign depgraph probe engine (`lib/depgraph`,
  zero third-party dependencies in all three dependency tables) enforcing
  DAG1..DAG5 including the three-dep-table sovereignty walk and the
  `Cargo.lock` resolved-graph gate (`sovereignty_gate.rs`); `scripts/check.sh`
  and `scripts/coverage.sh`; per-PR CI with a dedicated `sovereignty` job
  (`cargo test -p reovim-depgraph --test sovereignty_gate`). (#783)

### Changed
- Spec: three normative spec deltas (#789): PS1 (2.4 §8) restated
  storage-neutrally — atomic-visibility / durability-point /
  forward-recoverability contract; POSIX directory-swap retained as
  reference realization; LF17 (2.2 §3) added for statically registered
  modules — load via boot section-walk, LF3 drain/shutdown applies
  unchanged, physical `dlclose` vacuous, re-load within one process
  lifetime out of contract; DAG6 (1.2 §10) amended with three target
  classes (kernel-ABI: Linux raw syscall, libc FORBIDDEN; system-library:
  macOS/illumos/Windows vendor system library; freestanding: bare metal) —
  Linux floor unchanged in effect.
- Spec: Zero-Std Sovereignty is law (`DAG6`, 1.2 §10) — every product
  crate is `#![no_std]` and `alloc`-free including `arch/`, which owns
  the platform floor (syscall FFI, `_start`, panic handler, allocator,
  sync, all heap data structures); workspace `panic = "abort"`; the
  North Star gains the Mission-to-Mars reliability doctrine. Protocol
  purity + carrier seam (`SP15`/`SP16`, 7.3 §1a): the wire protocol is
  sans-IO pure over caller-provided buffers (`SP13` re-signed,
  `encoded_size` sizing contract, `ErrorCode::BufferTooSmall`); the
  carrier (UDS/TCP default; HTTP/WebSocket/gRPC/file possible) is a
  replaceable byte-mover. AB12 panic isolation re-specified for
  no-unwinder reality: panic disposition (`recover`/`halt`), the
  panic-time final ring flush (one kernel log buffer, no second
  log), first-panic quarantine via persisted state.
  `std::` realization claims scrubbed to `arch/` contracts. (#784)
- Spec: Dependency Sovereignty is law (`DAG5`, 1.2 §9) — the workspace
  dependency graph is closed to std + in-repo crates across all three
  dependency tables; OS access via `arch/`-owned FFI; North Star
  (fastest-reaction, 50-year survivability) stated in the spec README. (#782)
- Spec: the server-client wire protocol is redesigned from gRPC to an
  in-house framed protocol (7.3 full rewrite: SP9..SP14, message
  inventory with tags, deterministic byte codec aligned with the 6.3
  catalog, Hello/HelloAck handshake, reject/ErrorCode model, worked
  byte-level golden); 6.3 registers `FrameHeader` and fixes the
  fieldless-enum repr convention; ~20 chapters scrubbed of
  third-party mechanism assumptions. (#782)
- `Documentation/` is now the normative spec SSOT (v4 draft): architecture,
  process, state, domain substrate, view, ABI, surfaces, client,
  conformance, and development process chapters. (#777)
- Pre-0.16 docs and CI workflows moved to `archive/` (reference only). (#777)
