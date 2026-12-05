# Syntax module and installed parsers

Run `modules/syntax/build [OUTPUT]` from the repository root. It builds
`target/syntax.rvm` by default, containing the pinned tree-sitter 0.27.1
runtime and the module. Bash, a hosted C11 `cc` and the system dynamic loader
are required. This build performs no downloads or parser generation.
Only the runtime source is vendored; `vendor/NOTICE` owns its provenance.

From the Reovim checkout, run `scripts/syntax-install.sh rust` for Rust.
Rerun it after an editor update to get client-scoped notices. It installs the
payload, pinned parser and queries in `$XDG_DATA_HOME/reovim` (default
`~/.local/share/reovim`). Restart the matching editor. The `reovim` on your
PATH may be another build. Full checks use these parsers.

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

The installer and editor use `REOVIM_SYNTAX_MODULE` or the data directory's
`reovim/lib/syntax.rvm`. An unusable payload logs its failure to `/sys/log`.
Opening a recognized file without the module or its parser shows a notice once
per session and language in the row and `:messages`. Pinned languages include
the install command. Missing injected parsers appear in `dmesg` at info level.
Installation is manual.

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
directory and checks the `tree_sitter_<name>` symbol and ABI. A missing or
unusable parser returns `Unsupported`. Read its path and install command in
`dmesg`. Retry after installation. Loaded libraries stay until module unload.
The loader starts no process and makes no network requests.

Each accepted call returns an independent unnamed view offering the declared
view API. Open reads and validates UTF-8 source bytes and starts generation
1 unsettled, with no tree. Reads admit and poll background parsing. The view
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
or creating History. Parsing runs through the shared hosted job capability;
reads admit, poll and publish, keeping provisional tokens `settled: false`.
Exact reads return `Busy` until the current forest is ready. In-flight input
is immutable; later edits retain its progress and shift the completed forest
to current bytes. Deferred failures remain visible for that generation until
another edit or reopen. [TREE.md](TREE.md) owns lifetime, publication and
Client rules. Every
query/edit polls source changes: unchanged baseline
bytes preserve an overlay, source bytes matching the visible text acknowledge
it, and divergence makes the view sticky `Stale`. Without an overlay, changed
source bytes replace the snapshot. Clean queries do no source Read. Dirty
views read a snapshot and derive one UTF-8 replacement for incremental parsing;
overlay edits use their known replacement. Overflow re-snapshots open views and
parses fresh. If source events arrive during a snapshot, the view makes at most
three attempts, then returns `Busy` while retaining the previous state. Watches
close with handles. Ordinary reads/writes remain `Unsupported`.

Shared jobs compile queries once per language/kind without a live view or
execution context. Release/acquire readiness publishes complete queries;
unready highlights keep tokens provisional even after forest completion.
Exact projections return `Busy`; completion wakes the owner. Errors log once
on the next relevant read. Unload cancels observation without joining;
native code/data stays pinned through the final worker/cancellation lease.
The trusted [binding](../../kernel/abi/include/reovim-work.h) owns lifetime
rules outside the wire ABI.

`injections.scm` supplies child languages and included ranges. Forest refresh
and edits atomically replace the snapshot, retaining unchanged child parses
and query matches. Changed tree ranges and cached query-root scopes determine
which matches are refreshed; offsets retain conservative dependencies.
Missing injected parsers leave the host tree usable, with one info entry per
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

The SDK theme resolves capture names through dotted parents; unknown names
and spell/conceal metadata draw nothing. Plugin looks and tokens compose by
increasing priority, with Plugin looks first on ties and lexical capture
order retained. View spans paint above both; conceal attributes accumulate.
Editing continues after a syntax failure. The draft remembers a refused
parser open until reload or close.

## Live timing cells

`cat /module/syntax/perf` reads fresh_parse, incremental_parse, query, slice
and forest_job counters: attempts, failures, timed, total_ns, last_ns, max_ns,
view and generation. Token probes retain actual settled state and generation.
Parsing includes worker parser setup/destruction. forest_job covers background
forest execution; slice covers foreground fold/decoration projections.
Query covers injection evaluation and token captures/sorting/encoding;
it excludes preceding refresh. Background and foreground totals overlap and
must not be added as frame CPU. View/generation name the observed snapshot.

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
its counters. Native uses CLOCK_MONOTONIC with explicit clock_failures;
hosted uses Instant. Neither logs or allocates to observe. Shared syntax
counters use a metadata mutex; disabled probes avoid it.

`REOVIM_PERF_PROBES=off` disables stage clocks and bookkeeping; the collector
still measures endpoints and checks functional outcomes. `parse`, `query`,
`present` select individual probes; `all` selects all. Unset means off. Disabled stages
record no observations: zero counters then mean unavailable data, not zero
work. The portable adapter API also accepts untimed observations explicitly.

For the real PTY experiment, see [the evidence runner](../../scripts/README.md).
