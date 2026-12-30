# Reovim

Reovim is a high-performance, extensible editing system. Text is one domain,
not the shape of its core. Correctness, debuggability and measured performance
take priority over feature count.

## Status

v0.16.0-alpha.1 is the first release of the rebuilt editor, for trying out.
It is a terminal editor with Vim keys, a server that several terminals can
attach to, and a shell on the running editor. The
[changelog](CHANGELOG.md) names what it does and its known limits. The web
client and the Python and TypeScript SDKs, which v0.16 also requires, are
unfinished. v0.17 follows with Neovim feature parity.

## Install

The archive on the [releases page](https://github.com/ds1sqe/reovim/releases)
is for Linux on x86_64 with glibc 2.39 or newer. It holds the editor and
parsers for Rust, C, Markdown, Python, Lua, TOML, JSON, Fipe and HTML.

```sh
tar -xzf reovim-0.16.0-alpha.1-x86_64-unknown-linux-gnu.tar.gz
cd reovim-0.16.0-alpha.1-x86_64-unknown-linux-gnu
mkdir -p ~/.local && cp -R bin share ~/.local/
~/.local/bin/reovim FILE
```

From source, `cargo build --release --locked -p reovim` builds the editor and
`scripts/syntax-install.sh rust markdown markdown_inline` installs parsers;
[syntax](modules/syntax/README.md) lists the others.

## Use

```sh
reovim FILE...              # edit in one process
reovim server --root DIR    # serve DIR; then, in other terminals:
reovim tui FILE             # attach an editor
reovim cli                  # a shell on the running editor; try help
```

Space opens the key hints: `Space f f` finds files, `Space f b` buffers and
`Space /` greps. `Alt-x` lists the commands. `:w` saves and `:q` quits.

## Start here

- [Product goals](Documentation/README.md)
- [Core design](Documentation/Design/00-core.md)
- [Design chapters](Documentation/Design/README.md)
- [Debugging](Documentation/debugging.md) and
  [performance](Documentation/performance.md)
- [Contributing](CONTRIBUTING.md) and [coding style](CODE_STYLE.md)

## Check the current code

Contributor checks:

```sh
./scripts/check.sh
./scripts/ci.sh
```

The first command reuses successful toolchain-bound results and selects changed
components plus dependents. The second runs the same full matrix as GitHub CI,
using the exact stable/nightly versions in [ci.json](ci.json). It installs the
selected toolchains/targets and fetches dependencies; network access is needed.
Normal runs do not change the window. See CONTRIBUTING.md for updates.

The specification is a target, not evidence that a part is implemented.
Release scope and SDK obligations are stated once in Documentation.
Historical references remain in [heritage](Documentation/heritage/README.md)
and [performance reports](perf/README.md), as well as Git/reference worktrees.

## License

AGPL-3.0. See [LICENSE](LICENSE). For commercial licensing, contact
ds1sqe@mensakorea.org.
