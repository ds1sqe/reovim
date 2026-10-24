# modules

Modules the Kernel loads. Each Module holds one or more Drivers.

- `coreutils`: the Module that provides the Drivers under `/bin`:
  `stat`, `ls`, `tree`, `cat`, and `grep`.
- `fs`: the fs Driver: a directory on disk mirrored under one rd,
  as Containers and byte rds.
- `hello`: a C example Driver, showing the module ABI from outside
  the workspace.
- `search`: the search Driver: `open` starts a view over any rd it
  can read, filling with a pattern's matches a slice at a time.
- `sysutils`: the Module that provides the Drivers under `/bin` that
  face the Kernel itself: `log`, `dmesg`, `call`, `watch`, `date`,
  `uptime`, `capture`, and `keys`.
- [syntax](syntax/README.md): a hosted C Module loading separately
  installed tree-sitter parsers; view computation is still unsupported.
- `text`: the text Driver: a Buffer over any rd, with edit history
  and a `publish.save` back to the source.
