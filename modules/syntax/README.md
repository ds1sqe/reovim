# Syntax module and installed parsers

Run `modules/syntax/build [OUTPUT]` from the repository root. It builds
`target/syntax.rvm` by default, containing the pinned tree-sitter 0.27.1
runtime and the module. Bash, a hosted C11 `cc` and the system dynamic loader
are required. This build performs no downloads or parser generation.
Only the runtime source is vendored; `vendor/NOTICE` owns its provenance.

Install the eight milestone parsers separately:

```sh
scripts/syntax-install.sh rust c markdown markdown_inline python lua toml json
```

The installer fetches the immutable commits in `parsers.tsv`, which covers
all parsers installed in the user's Neovim catalogue. Full checks install only
the eight milestone languages above. The installer always builds parser
libraries with `cc`, so those eight generated grammars need no
`tree-sitter` CLI. A `generate=true` entry instead requires the installed CLI
to run `tree-sitter generate` before the same cc build; an absent CLI fails
with an explanation. Parser libraries contain only their language entry and
external-scanner exports; each holds no tree-sitter runtime.

The one module setting, `REOVIM_SYNTAX_PARSER_DIR`, selects the parser directory
at module load. Its default is `$XDG_DATA_HOME/reovim/site/parser`, or
`$HOME/.local/share/reovim/site/parser` when XDG_DATA_HOME is unset/empty.
The installer uses the same setting. Use an absolute path. Adjacent directories
follow Neovim's layout:

- `parser/<language>.so`: the native parser.
- `parser-info/<language>.revision`: its immutable grammar commit.
- `parser-info/<language>.queries`: query-source pins and installed closure.
- `parser-info/<language>.licences/`: original licences/notices and origins.
- `queries/<language>/*.scm`: the pinned query files, including inherited parents.

Query pins belong to the two `@` rows in `parsers.tsv`; `query-closure.tsv`
lists each pinned language's required files. Missing upstream query kinds
remain absent; markdown_inline provides only highlights. `NOTICE` names each
source and licence. Query installation does not implement query evaluation.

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
view API. Open reads and validates UTF-8 source bytes, parses with the loaded
language and starts generation 1. The view keeps its source Rd; it opens a
READ source handle for the initial snapshot, then holds one while the view
itself is open. Closing the last view handle releases the source and retires
the view. Open view handles prevent module unload; unopened views are freed
on unload. Source failures propagate, including Gone after source retirement.

`node(at)` returns parser kinds and byte ranges, innermost first, including
anonymous, ERROR and MISSING nodes under the [view contract](api/src/lib.rs).
`edit` applies a generation-checked UTF-8 overlay without writing the source
or creating History. Every query/edit polls source changes: unchanged baseline
bytes preserve an overlay, source bytes matching the visible text acknowledge
it, and divergence makes the view sticky `Stale`. Without an overlay, changed
source bytes replace the snapshot. Clean queries do no source Read. Dirty
views read a snapshot and derive one UTF-8 replacement for incremental parsing;
overlay edits use their known replacement. Overflow re-snapshots open views and
parses fresh. If source events arrive during a snapshot, the view makes at most
three attempts, then returns `Busy` while retaining the previous state. Watches
close with handles. `tokens` and ordinary reads/writes remain `Unsupported`.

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
Full checks install the eight languages into
`target/syntax/site/`, caching their sources under `target/syntax/sources/`.
