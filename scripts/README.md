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

The generated 40 KiB Rust fixture repeats the committed native-test corpus.
After ten warm-up pairs, it measures 400 insert/backspace keys, 200 scrolling
keys and 100 saves. Each serial attempt times the write of its key to the PTY
through receipt of its complete changed frame (final cursor-show bytes).
Unchanged queued frames remain in raw output and the attempt record, without
resetting the timer or resending input. Tree counter deltas verify work after
the endpoint; their reads are outside the timed interval. Esc/undo and saved
bytes have functional checks. Missing frames/counters or semantic mismatch
fail the run; successful operations report nearest-rank p50/p95/p99/maximum.
Each operation's p99 must be at most 16 ms; every larger sample is retained.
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
arrivals against that original timestamp; its last-frame p99 has the same
16 ms gate. Aggregate per-action stage work is reported separately from each
stage's last invocation; a 256-edit capacity flush includes its extra empty
query. Frame time already includes query time, so do not sum those overlapping
stages. Probe-disabled stage percentiles are unavailable, never zero.
CPU usage includes the editor and observer CLI children. `/proc` snapshots name
the editor's RSS/high-water mark and context switches; neither measures the
whole machine or proves why an individual process was descheduled.

One persistent piped CLI observes both cells by resolved `rd:<number>` paths.
It avoids creating a new Client per sample and the resulting server metadata
churn. Source positions and query deltas check that each measured `j` advances
one source line and requests one new viewport; the initial thirty motions
place the cursor below the first viewport before timing scrolling.
