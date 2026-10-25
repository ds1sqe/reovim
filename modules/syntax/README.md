# Syntax module and installed parsers

Run `modules/syntax/build [OUTPUT]` from the repository root. It builds
`target/syntax.rvm` by default, containing the pinned tree-sitter 0.27.1
runtime and the module. Bash, a hosted C11 `cc` and the system dynamic loader
are required. This build performs no downloads or parser generation.
Only the runtime source is vendored; `vendor/NOTICE` owns its provenance.

Install the payload and the milestone parsers in one step:

```sh
scripts/syntax-install.sh \
    rust c markdown markdown_inline python lua toml json fipe html
```

The installer fetches the immutable commits in `parsers.tsv`, which covers
all parsers installed in the user's Neovim catalogue. Full checks install the
ten milestone languages above, including HTML for injected markup. The
installer always builds parser libraries with `cc`, so those grammars need no
`tree-sitter` CLI. A `generate=true` entry instead requires the installed CLI
to run `tree-sitter generate` before the same cc build; an absent CLI fails
with an explanation. Parser libraries contain only their language entry and
external-scanner exports; each holds no tree-sitter runtime.

The editor optionally loads `REOVIM_SYNTAX_MODULE`, or
`$XDG_DATA_HOME/reovim/lib/syntax.rvm`, falling back to
`$HOME/.local/share/reovim/lib/syntax.rvm`. The installer builds the payload at
that same path. A missing payload is silent; a present unusable one writes one
warning to `/sys/log` and editing continues. Startup never installs anything.

`REOVIM_SYNTAX_PARSER_DIR` selects the parser directory
at module load. Its default is `$XDG_DATA_HOME/reovim/site/parser`, or
`$HOME/.local/share/reovim/site/parser` when XDG_DATA_HOME is unset/empty.
The installer uses the same setting. Use an absolute path. Adjacent directories
follow Neovim's layout:

- `parser/<language>.so`: the native parser.
- `parser-info/<language>.revision`: its immutable grammar commit.
- `parser-info/<language>.queries`: query-source pins and installed closure.
- `parser-info/<language>.licences/`: original licences/notices and origins.
- `queries/<language>/*.scm`: installed query files, including inherited parents.

Upstream query pins belong to the `@` rows in `parsers.tsv`; `query-closure.tsv`
lists each pinned language's required files. Missing upstream query kinds
remain absent. Plugin-owned [decorations](DECORATIONS.md) use `@reovim` closure
rows; their Git blob identities and repository licence join installed provenance.
Fipe's queries map source paths to installed files; local inputs need Git.

The installer caches complete source archives and extracted trees by repository
and commit under `$XDG_CACHE_HOME/reovim/syntax` (else `$HOME/.cache/...`).
`REOVIM_SYNTAX_CACHE_DIR` selects a different installer cache. A matching
installed revision and query metadata makes installation a no-op. Revision
mismatch rebuilds the parser; query-pin changes refresh the installation.
Already-installed or fully cached source inputs work offline. An uncached
source requires HTTPS; fetch failure stops without replacing the parser or
its revision. Compiler/build failure also preserves the installed parser.
Cache access is serialized with `flock`; installing also needs curl and tar.

`/module/syntax/open` serves the [syntax declaration](api/src/lib.rs).
A language name is an ASCII key matching `[a-z][a-z0-9_]*`, at most 64 bytes.
Invalid names return `Invalid` without loading or warning. There is no compiled
language list: on first open the module loads `<name>.so` from its parser
directory, resolves `tree_sitter_<name>` and checks its tree-sitter ABI. A missing,
unloadable or incompatible parser returns `Invalid` and writes one warning
to `/sys/log`, naming the language/path and installation command. Read it
with `dmesg`. Failed loads may be retried after installation. Successful
libraries stay loaded until module unload; no process or network is started.

Each accepted call returns an independent unnamed view offering the declared
view API. Open reads and validates UTF-8 source bytes and starts generation
1 unsettled, with no tree. Reads begin parsing in bounded slices. The view
keeps its source Rd; it opens a
READ source handle for the initial snapshot, then holds one while the view
itself is open. Closing the last view handle releases the source and retires
the view. Open view handles prevent module unload; unopened views are freed
on unload. Source failures propagate, including Gone after source retirement.

The [tree consumer contract](TREE.md) declares injected-language and
text-object reads. The shared draft `syntax` READ child offers all view
projections over one overlay; the `tokens` child remains a tokens-only alias.
Vim requests captures through the host and resumes its pending operator once
exact syntax is available; later keys stay queued in order.

`language(at)` selects the deepest included language; `node(at)` returns
parser kinds and byte ranges in that tree, innermost first, including
anonymous, ERROR and MISSING nodes under the [view contract](api/src/lib.rs).
`edit` accepts a generation-checked UTF-8 overlay without writing the source
or creating History. Parsing continues in cooperative 4 ms slices on token
reads; provisional answers carry `settled: false`. Exact reads advance one
shared 4 ms slice, at most once per 8 ms window, and return `Busy` until
settled. In-flight input is immutable;
new edits retain its progress and shift the completed forest to current
bytes. Deferred failures stay visible for that generation until another edit
or reopen. [TREE.md](TREE.md) owns the pending forest and Client rules. Every
query/edit polls source changes: unchanged baseline
bytes preserve an overlay, source bytes matching the visible text acknowledge
it, and divergence makes the view sticky `Stale`. Without an overlay, changed
source bytes replace the snapshot. Clean queries do no source Read. Dirty
views read a snapshot and derive one UTF-8 replacement for incremental parsing;
overlay edits use their known replacement. Overflow re-snapshots open views and
parses fresh. If source events arrive during a snapshot, the view makes at most
three attempts, then returns `Busy` while retaining the previous state. Watches
close with handles. Ordinary reads/writes remain `Unsupported`.

One module-owned worker reads query files and compiles each language/kind
once, shared by all views. First requests queue highlights, injections and
textobjects in that order. It touches no view and calls no Kernel or Client
callback. A release/acquire ready flag publishes each complete query; callers
never inspect partially compiled state. Until needed queries are ready,
tokens remain unsettled and exact reads return `Busy`. Errors are retained
and logged once on the caller's next relevant read. Unload abandons queued
work and joins the active compile before freeing queries or grammar libraries;
no thread survives the module.

`injections.scm` supplies child languages and included ranges. Forest refresh
and edits atomically replace the snapshot, retaining unchanged child parses
and query matches. Changed tree ranges and cached query-root scopes determine
which matches are refreshed; offsets retain conservative dependencies.
Missing injected parsers leave the host tree usable, with one warning per
missing name; missing injection queries mean no children. Unsupported injection
syntax refuses the forest. Depth, tree, range and shared work limits are in
[the tree contract](TREE.md); exhaustion preserves the previous snapshot.

`tokens(from,to)` evaluates installed highlights over that same forest.
Child captures intersect included ranges before viewport filtering, matching
Neovim's highlighter even when one capture spans disjoint included regions.
Queries compile once per language, and are released before grammar unload.
Inheritance follows the leading `inherits` modeline (including optional
parents); `extends` uses the site's single installed file. Inherited files
are concatenated before the child's file. Repeated inherited files retain
Neovim's duplicate captures; cycles are refused.
The closure is bounded to 32 files and 1 MiB. Missing highlights, query compile
errors, unknown predicates/directives and unsupported pattern syntax give
`Unsupported` and one `/sys/log` warning per language per module lifetime.
Reload the module after repairing query data.

Predicates include `eq?`, `any-of?`, `contains?`, `lua-match?`, `match?`,
`has-parent?`, `has-ancestor?` and their `not-` forms. Repeated captures use
Neovim's all/any semantics. Lua patterns support byte classes, ranges, `.`,
`^`, `$`, `*`, `+`, `?`, `-` and capture parentheses without backreferences.
Balanced/frontier patterns, backreferences and unsupported syntax are refused.
The Vim subset accepts ASCII literals, positive ASCII classes, anchors and
`*`, `+`, `?` (optionally prefixed by `\v`); other Vim regex syntax is refused.
No pinned milestone highlight file currently uses `match?`. Injections also
support exactly the pinned C/Rust re2c pattern `/\\*!([a-zA-Z]+:)?re2c`.
Other grouped Vim expressions are refused. HTML's inherited MIME-language
`gsub!` supports only `(.+)/(.+)` -> `%2` on `injection.language`; other
transformations are refused.
`set! priority` supplies capture priority (default 100), using a `u32` wire
field restricted to 0..=65535. Invalid priorities refuse the language's
highlights at load. Match priority overrides capture priority; repeated settings
use the last value at each level. Sorting remains independent of priority.
Conceal and URL metadata are omitted from tokens; Markdown owns those later
presentation/link contracts. `offset!` adjusts capture ranges. `trim!` is absent from this highlight
closure and is refused, as are other unimplemented directives.

Answers keep whole intersecting captures, with the ordering and bounds in the
[view declaration](api/src/lib.rs). Predicate helpers starting with `_` are
omitted; `spell`, `nospell` and `conceal` are retained. More than 4096 captures,
a kind longer than 128 bytes, over 256 concurrent query matches, or exhaustion
of the shared 1,000,000-unit query/predicate budget returns `NoSpace` with no
partial answer. The progress callback charges tree-sitter work in batches of
1000; predicate scans and matcher transitions share that budget. These are
work bounds, not a wall-clock guarantee.

Regenerate the private C declarations after changing the Rust contract:

```sh
cargo run -p reovim-syntax-api --example c > modules/syntax/apis.h
```

The example's test checks drift. The real native ABI test exercises the
XDG parser-directory default and override, warnings, language opens, invalid
names without warnings, unload/reload, overlays and generations, UTF-8 edit
boundaries, source failure/recovery, exact node ancestry, Unicode, EOF, ERROR,
MISSING and depth overflow, warm installation without tools/network,
revision-mismatch reinstall and uncached offline failure. A test-only library
exporting a new key backed by the installed Rust grammar proves that a ninth
key (including digits) needs no module change or additional grammar download.
Full checks install the milestone languages into
`target/syntax/site/`, caching their sources under `target/syntax/sources/`.

The native corpus tests compare every query projection against committed
Neovim facts for every installed language. The linked corpus documentation
also gives the single command that checks fresh Neovim facts and native
results together. To regenerate them using the installed
pinned parsers and queries (no default runtime queries):

```sh
nvim --headless -u NONE -l scripts/syntax-oracle.lua target/syntax/site
```

[Corpus provenance and Neovim version](../../kernel/abi/tests/syntax/corpus/README.md)
are retained alongside the captures. Unknown query syntax, inherited/optional
parents, offsets, overflow, work limits and ordering ties have separate tests.

## Client painting

The Client chooses a parser by filename extension using Neovim v0.12.6's
literal extension data, restricted to pinned languages, plus Fipe and explicit
extension-only choices for content-sensitive entries (including `.h` as C).
Content/shebang detection is not implied; injected languages come from the
server view's installed queries.
The TUI queries `/self/dev/buffers/N/tokens` for visible source rows.
Eight viewport ranges are retained by the Client cache and invalidated together
on edits and relevant polled events. View generations are checked by that cache;
no captures are retained by the TUI between frames.

The SDK theme resolves capture names with dotted parent fallback; unknown names
and spell/conceal metadata draw nothing. Increasing capture priority paints
later, with capture order breaking ties. Plugin looks paint above tokens and
View spans (selection/search) above those. Syntax failures leave editing usable.
An Invalid/Unsupported parser open is remembered until the draft reloads or
closes, giving one missing-parser warning per draft rather than per frame.

## Live timing cells

`cat /module/syntax/perf` reads the hosted module's fresh_parse,
incremental_parse, query and slice counters. Each exposes attempts, failures,
timed, total_ns, last_ns, max_ns, view and generation. Query probes also retain
the last successful token answer's settled flag and generation. Parsing
includes parser setup
and destruction. Query observations include each injection evaluation
(predicates and range grouping) and each token answer (all tree captures,
sorting and encoding). Token timing excludes its preceding refresh; injection
queries during refresh have their own observations. View/generation describe state at observation,
so initial parsing precedes assignment of its view rd and first generation.

`cat /self/dev/present` reads the Client's frame, handoff and input counters
with the same timing fields. Frame covers layout/display publication; handoff
covers ANSI encoding through stdout flush. Input starts after terminal decode,
before key mapping, and ends at flush. Same/quit inputs have separate counts.
Read another Client through `/session/N/client/N/self/dev/present`.
The adapter supplies monotonic durations; portable Client code reads no clock.
Failures count attempts, without claiming a successful presentation.

Counters saturate. Reads starting at offset zero capture a per-handle snapshot;
later chunks retain it. The syntax cell permits sixteen concurrent handles
and 4096 bytes per snapshot; exhaustion returns NoSpace. Module reload resets
its counters. Native timing uses CLOCK_MONOTONIC; clock_failures is explicit.
The hosted adapter uses Instant. Neither path logs or allocates to observe.
The existing link and debug-log clocks remain unchanged.

`REOVIM_PERF_PROBES=off` disables stage clocks and bookkeeping; the collector
still measures endpoints and checks functional outcomes. `parse`, `query`,
`present` select individual probes; unset or `all` selects all. Disabled stages
record no observations: zero counters then mean unavailable data, not zero
work. The portable adapter API also accepts untimed observations explicitly.

For the real PTY experiment, see [the evidence runner](../../scripts/README.md).
