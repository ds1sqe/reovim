# CLI command declarations

A surface is the Client-owned home of a line session, such as `/self/cli`,
`/self/vim` or `/self/term`. Its `env` child holds named text values through
[the SDK env API](../../sdk/rust/src/env.rs). The surface owns `cwd` and
`cwd.previous`. `Shell` caches cwd for prompts and path completion and
refreshes it from the surface. Execution belongs to `exec.line`.

`commands.fipe` owns `cli.cd`, `cli.pwd`, `cli.help` and `cli.source`.
`env.fipe` owns `cli.env.where` and `cli.env.log`. The display names of the
latter are `env.where` and `env.log`. The Fipe executor registers the texts
once under their owner modules. It imports each command at Session creation,
and imports `cli.env` as `env`. These lexical imports precede prelude lookup;
the reserved `commands` namespace holds shared types only. Coreutils owns
`put`, `append` and `pour` in
[its command text](../../modules/coreutils/commands.fipe). The SDK declares
`resource path`, an untyped resource reference held only for the current run.

`exec.line`, `load` and `source` take the surface home path.
Exports keep the surface in which they were loaded. `cd` defaults to `/`; `cd "-"`
exchanges cwd and its previous directory. A file or an unresolved target
fails without changing cwd. `pwd` is a host value, read at every use.
`help "pwd"` names text; an unquoted bound name would evaluate that name.
`reovim cli help pwd` quotes the name itself: of its arguments only the first
word, and the one after a `|`, is a command.

`cat` prints a cell that declares the type of its value as text, and with
`-raw` its bytes. `tree` with no depth stops after 2,000 entries.
A script may `use` an api that no crate here links: `client.NAME` is found
under the `/self` of any Client and `MODULE.NAME` under that Module. A session
takes its declarations when it begins and learns none once it holds a line.

Strings print as text and checked byte vectors retain their bytes in the
evaluator. With color off presentation escapes are stripped, but not from a
`cat -raw` line; the CLI buffer turns styles into spans and Vim status text
is plain. Evaluation Show casts render plain data; final-value presentation
uses the surface screen/color. The explicit `show` request field owns that
distinction
([adapter](../fipe/src/command.rs)).

`env.where key` shows the active `with` value and every surface-to-root
level, including unset levels. A star identifies the selected value.
`env.log` reads only `env: ` entries of the existing `/sys/log` stream,
optionally starting at a sequence with `env.log -from N`.

`exec.metadata(surface)` returns command names, forms, doc lines and flags.
`help` and shell completion consume those records, including loaded public
functions under their qualified names. CLI doc lines come from the declaration
syntax; loaded function doc lines come from their binding syntax. Help keeps
the 32-column doc alignment. Completion accepts incomplete names and flags
without submitting the unfinished line for execution.

All hosts hand their lines to `exec.line`: the terminal uses `/self/term`,
the cli buffer `/self/cli`, and Ex/bindings `/self/vim`. Ex alone owns its
range, bang and quoted final String tail. Completion uses `exec.metadata`
only. There is no token-filling parser or method-0 bin entry point.

`>` is comparison. Finite writes use `value | put path` or `| append path`;
stream writes use `follow path | pour destination`. Writes require the
caller's rights; only fs directories create a missing file. The surface's
follow loop drives `pour` and closes both streams on EOF, failure or cancel.

`source "file.fipe"` checks the file before effects and runs it in the same
surface Session after the requesting line. Its output, diagnostics, tier
and any returned stream go back to that host. Loaded functions use their
qualified file-module names, for example `math.add 2`.
