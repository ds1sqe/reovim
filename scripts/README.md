# scripts

The contributor checks, and the end-to-end runner.

- `check.sh`: the local gate. It runs on `RUSTUP_TOOLCHAIN` when a
  caller has pinned one, and on ci.json's `rust-stable` pin otherwise,
  saying which in its first line; a pin that is not installed stops it
  (exit 3), naming it and that `ci.sh` installs it. It selects the
  components that changed and their dependents, reusing toolchain-bound
  results through `check-cache.sh`; `--full` runs everything.
- `ci.sh`: the same matrix GitHub CI runs, on the toolchains pinned in
  `ci.json`. It installs what it needs, so it wants the network.
- `package.sh OUT-DIR`: the release archive for Linux on x86_64: the editor,
  the syntax payload, ten parsers and the licences. It needs a clean tree.
- `check-layout.sh`: on every run, check tracked code for files over
  1,000 lines and production Rust for inline `#[cfg(test)]` modules.
  Split long files by meaning. Move test bodies into `tests.rs`,
  `*_tests.rs` or `tests/` and keep the module declaration in place.
  As files shrink, lower their counts in `layout/long-files.txt` and
  remove entries at 1,000 lines or fewer. Remove paths from
  `layout/inline-tests.txt` when their tests move out. Keep both lists
  sorted. Run `layout/cases.sh` for the scratch cases included in `--full`.
- `check-style.sh`: line width and trailing whitespace over the
  governed Rust, shell, TOML and YAML sources.
- `check-documentation.sh`: local links and readability bounds for the
  active documentation.
- `e2e.py`: server and CLI scenarios against already-built binaries;
  the scenarios themselves are in `e2e_cases`.
- [syntax-install.sh](../modules/syntax/README.md): install pinned native
  parsers, query files and licences into Reovim's data directory.

`syntax-perf.py BINARY ARTIFACT-DIR` runs a release editor under a child PTY
inside its own tmux server. Install the nine parsers first; set
REOVIM_SYNTAX_MODULE and REOVIM_SYNTAX_PARSER_DIR to those artifacts when using
an isolated installation. The output directory must be new. No paths on the
build machine are hardcoded. Python's standard library and tmux are required.
`syntax-perf.py --self-test` checks its fixture and percentile/ANSI helpers.
`REOVIM_PERF_WORKLOAD=runtime` tests live typing. Last completed 2026-12-16.
`REOVIM_PERF_NUMBERS=1` enables number and relativenumber, verifies both
option cells and captures the gutter before running the same workload.
`REOVIM_PERF_WRAP=1` enables wrap, verifies the option cell and captures the
wrapped view before measuring that unchanged 40 KiB workload.

The standard run also opens and closes 24 horizontal splits in its 40 KiB
Rust fixture before changing the layout or editing. Each `open_split`
sample runs from the Enter after `:split` to the first PTY frame showing
the fixture above and below the divider. The same 16 ms limit applies.

Set `REOVIM_PERF_FENCED=1` for the fixed 40 KiB Markdown Rust-fence
workload: ten warm-up pairs, then 400 measured insert/backspace keys.
It uses the same PTY endpoint, observers, raw records and hard wall/service
gates, checks final fenced Rust colours and unchanged Buffer/file bytes,
and omits scrolling, save and prompt workloads. Baseline mode is unavailable
for this parsed-fence workload.

Shipped syntax and presentation counters default off. Collectors explicitly
export their selected `REOVIM_PERF_PROBES` mode (default `all`) to the child
and record it as `probe_mode`; `off` keeps endpoint and semantic checks.

For causal attribution on that workload, set `REOVIM_PERF_FRAME_TRACE=1`
with `REOVIM_PERF_PROBES=all`. It requires the bare same-thread Linux
editor and a Markdown draft. The existing 64-frame presentation history
then also retains wall/thread-CPU times for tokens, the actual Markdown
looks provider, syntax slices and output handoff, plus frame CPU and observer
work. No second stream or editing-path file sink is created. The portable
TUI receives a hosted clock; with tracing disabled it reads no clock or
extra syntax counters. Missing clocks, records or expired sequences fail
attribution instead of becoming zero. The bounded observer reply is 64 KiB.

`frame_trace` in each raw sample preserves those sequenced observations.
Remaining TUI time is frame minus token/looks time; those scopes are disjoint.
Syntax slices are nested evidence within the frame, not another addend.
Wall minus thread CPU includes descheduling and blocking, not proof of a
scheduler cause. Public syntax counters are read immediately before/after
each traced frame on that same thread, outside its service clock; their
cost is retained as observer work. Trace admission uses the existing ring
without allocation or output. Estimate: two counter snapshots and two clock
reads per timed boundary, plus fixed ring storage. Measure its actual cost
with fresh trace-off/on/on/off runs of this same workload and retain p99,
CPU, memory and raw samples side by side; never subtract the overhead.

The generated 40 KiB Rust fixture repeats the committed native-test corpus.
After ten warm-up pairs, it measures 400 insert/backspace keys, 200 scrolling
keys and 100 saves. It then measures 400 minibuffer edits and 400 incremental
search edits, asserting the prompt row, unchanged source bytes and no source
reparse. Baseline mode omits these Chrome phases. The same wall/service gates
cover all phases. The combined collector has a 30-minute limit. Each serial
attempt times the write of its key to the PTY
through receipt of its complete changed frame (final cursor-show bytes).
Unchanged queued frames remain in raw output and the attempt record, without
resetting the timer or resending input. Tree counter deltas verify work after
the endpoint; their reads are outside the timed interval. Queued frames are
drained before each input clock and retained with their service attribution.
Source settlement also drains every frame already emitted by the adapter.
Observer waits drain the editor PTY too, so queued output cannot block the
editor's observer reply. Complete frames retain their receipt timestamps
in order; buffered frames drain together before another counter read.
Saves time the key through the first "writing" frame. The workload then
waits for the later "written" frame, with the same bounded collector, before
asserting disk bytes and issuing another save. `save_written_ns` reports
key-to-written p50/p95/p99/maximum separately, without a durability latency
gate. Each save attempt retains `written_wall_ns`. With probes off the
collector reads counters after the screen goes quiet. On save it also
requires the confirmation before that read. With probes on, counter reads
can fall between frames, so the result labels those runs diagnostic only.
Esc/undo and saved bytes have functional checks. Missing frames/counters or
semantic mismatch fail the run; successful operations report nearest-rank
p50/p95/p99/maximum.
Every key-to-first-frame wall sample must be at most 16 ms. Each continuation
frame's service time (present.frame plus handoff) has the same gate. Frame
sequences select individual observations from the cell's 64-frame history;
an expired or missing sequence fails attribution. All arrival gaps and
key-to-settled wall times are retained separately, with p50/p99/maximum.
The 20 ms input poll
and observer scheduling shape settlement latency, not frame service time.
The runner observes the last token answer's settled flag and generation from
the perf cell; it never calls tokens to advance parsing outside a frame.
Final colours are checked after settlement. With query probes off, ANSI quiet
draining supplies an unobserved settlement approximation; service time is
unavailable with presentation probes off. Compare off/on settlement numbers
side by side to expose observer cost.
This endpoint includes the PTY transport, not tmux repaint or physical display.

Raw samples, terminal captures, environment and result stay in the artifact
directory even on failure. REOVIM_PERF_BASELINE=1 omits unavailable counter
reads for an unchanged-editor baseline. For probe calibration, run independent
new directories with REOVIM_PERF_PROBES set to off, parse, query, present or all;
use off/all/all/off order for combined comparisons on a quiet machine. Do not
subtract clock overhead or hide failed runs. Baseline and probe runs must use
the same functional workload and retain their actual build identities.

The runner also retains a 250 ms idle process observation and 100 queued
insert/backspace pairs. A pair uses one PTY write and records both frame
arrivals against that original timestamp; both initial input frames have
the same 16 ms wall gate. Aggregate per-action stage work is reported
separately from each stage's last invocation; capacity flushes acknowledge
edits without forcing a parse. Frame time already includes query time,
so do not sum those overlapping stages. Probe-disabled stage percentiles
are unavailable, never zero.
CPU usage includes the editor and observer CLI children. `/proc` snapshots name
the editor's RSS/high-water mark and context switches; neither measures the
whole machine or proves why an individual process was descheduled.

One persistent piped CLI observes both cells by resolved `rd:<number>` paths.
It avoids creating a new Client per sample and the resulting server metadata
churn. Source positions and query deltas check that each measured `j` advances
one source line and requests one new viewport; the initial thirty motions
place the cursor below the first viewport before timing scrolling.

`picker-perf.py BINARY ARTIFACT-DIR` runs a release editor in a child PTY
inside tmux, using Python's standard library and `picker-collector.py`.
The artifact directory must be new. Run on a quiet machine with
REOVIM_PERF_PROBES=off and all in separate directories; compare the raw
results without subtracting calibration. `--self-test` checks the collector.

The workload creates 10,000 eligible files plus 10,000 files under an
ignored directory, opens the file picker, types while pages
arrive, then measures 400 query insert/backspace keys over the complete
source after ten warm-up pairs. It also narrows/opens a file, switches a
Buffer and chooses a command through M-x. REOVIM_PICKER_SOURCE may name an
existing fixture containing candidate00000.txt through candidate09999.txt.

Samples run from the PTY key write to receipt of the complete requested
frame, ending at cursor-show bytes. Unrelated frames remain in the raw
stream and attempt record; the timer is never restarted. The result keeps
open latency, loading input times, progress timestamps, completion time,
pages/second and full-source query p50/p95/p99/max. Presentation intervals
include idle wait and are not frame service times. The 16 ms gate applies
to opening and every measured input frame during loading and after
completion; query p99 is reported separately. Every failed
attempt, raw terminal stream and capture stays in the artifact directory.

The picker collector checks the prompt and query on the cursor row. After
the picker journeys it uses the blank lower third of the one-line fixture
above the status row to see the hints drawer appear and disappear. Group
names and descriptions can change without changing the measurement.
Each prefix has two seconds to show the drawer, including any unrelated
frames. On a failed step both workloads report the step and the last
complete screen, when available, in `result.json`. Both scripts exit 0 on
success, 1 for a completed run outside the limits and 2 for a stopped run.

The picker collector waits for visible which-key continuations and
retains 200 input-to-frame cancellation samples after ten warmups. Each
trial waits for the editor’s hint delay, so a run can take a few
minutes. The same 16 ms input bound applies; the intentional delay is
outside the measured cancellation endpoint. `whichkey-visible.txt` and
the raw terminal stream retain the displayed hints.

New picker fixtures include a self-ignoring `.gitignore` and an excluded
10,000-file subtree, exceeding the candidate cap before filtering. Reused
legacy fixtures remain read-only; the environment records whether the
ignored subtree was present.
