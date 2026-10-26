# Coreutils directory grep

`reovim cli grep PATTERN DIR` searches the directory Container through
[Search](../search/README.md). Native argv accepts `grep -l PATTERN DIR`
for one path per matching file. Relative argv directories start at the
CLI process cwd, mapped by [Fs](../fs/native.md) within its grant. Absolute
Resource paths retain namespace meaning. The Fipe entry is explicitly
`grep_dir PATTERN DIR`, with `-files` for paths only. The original piped
`grep PATTERN` byte filter, declaration and tests are unchanged.

Search owns the matcher, nested ignore rules, binary and UTF-8 policy,
limits, and DFS/byte ordering. Patterns use its Vim syntax, smartcase and
`\c`/`\C` overrides. Each match emits `path:line:col:text`, relative to DIR;
line and byte column start at one. Multiple matches on a line repeat that
line. Line text excludes LF and preserves CR. Source leases are validated
before line publication; a changed source is an error.

Skipped binary and invalid UTF-8 files produce stderr notes. Per-file
failures also go to stderr and the walk continues. Exit status is 0 if
there was a match, 1 if none, and 2 on any failure, including partial
failure after successful rows. A skip alone does not force exit 2.

The returned Stream declares SDK
[command_stream/1](../../sdk/rust/command-stream.md), reusing Interface
process observer values. The CLI drains stdout and stderr separately,
observes the retained exit status and displays declared Search progress
on a terminal. Ctrl-C cancels the walk, releases its Search root and exits
130. Last observer close also cancels. No native process or wait is added;
work remains owner-affine under Search's placement contract.

Each read advances at most one bounded producer turn and returns at most
64 KiB. The facade retains one Search page (32 matches), one outcome page
(256 entries), one leased line window (Search's 1 MiB line bound plus
64 KiB read-ahead), and bounded output queues. It does not retain all
formatted output. Search separately owns its documented retained result,
walk and outcome bounds. Slow consumers apply backpressure.

Raw Resource READ provides stdout at the current forward byte frontier;
Pending is Busy and replay is Stale. Consumers needing stderr, progress
or exit status use the declared capability. Reading only stdout cannot
establish successful command completion.
