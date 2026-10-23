# CLI command declarations

A surface is the Client-owned home of a line session, such as `/self/cli`,
`/self/vim` or `/self/term`. Its `env` child holds named text values through
[the SDK env API](../../sdk/rust/src/env.rs). The surface owns `cwd` and
`cwd.previous`. A legacy `Shell` caches these values for prompts and old
callers; it refreshes them before running and writes changes through env.
Unbound shells retain local state until their host binds them.

`commands.fipe` owns `cli.cd`, `cli.pwd` and `cli.help`.
`env.fipe` owns `cli.env.where` and `cli.env.log`. The display names of the
latter are `env.where` and `env.log`. The Fipe executor registers the texts
once under their owner modules. It imports each command at Session creation,
and imports `cli.env` as `env`. These lexical imports precede prelude lookup;
the reserved `commands` namespace holds shared types only. Coreutils owns
`put` and `append` in [its command text](../../modules/coreutils/commands.fipe).

`exec.line`, `load` and `source` take the surface home path.
Exports keep the surface in which they were loaded. `cd` defaults to `/`; `cd "-"`
exchanges cwd and its previous directory. A file or an unresolved target
fails without changing cwd. `pwd` is a host value, read at every use.
`help "pwd"` names text; an unquoted bound name would evaluate that name.
Values retain the line service's Fipe Show encoding, including String quotes.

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

During the shell migration, undeclared PATH commands still contribute their
legacy metadata. Hosts without Fipe retain builtin help/completion metadata.
The parser and these compatibility paths are removed at the host cutover.
