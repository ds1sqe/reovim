# Changelog

For old changelog, see `changelog/CHANGELOG-{version}.md`

## Unreleased

### Added

- `:w >> NAME` appends the text or a range to a file, `:w >>` to its own.
  A read-only file needs `:w! >> NAME`.
- Tab behind `:w`, `:up`, `:wq` and `:x`, also with a `!`, writes the backslash
  that a file name with `%`, `#` or a leading `$`, `!` or `>` needs.
- `reovim --version` and `reovim --help`. Both said `host: Io` without a
  terminal, and opened a file of that name in one.

### Changed

- `:w !cmd`, `:w $VAR/x` and `:w %.bak` no longer make a file of that name.
  They are refused; a backslash, as in `:w \%.bak`, names such a file. `:up`,
  `:wq` and `:x` do the same.
- `:e` and other commands ask a server over a slow link once for each name,
  which takes about a third off the time in which `:e` shows a file.
- A file opens in a quarter of the time over a slow link, and a long file or
  one many directories down in a fifth: while it starts, the editor asks for
  each name once, leaves the notices of the log for after the text, and asks
  for several things at once where none of them needs another.

### Fixed

- `:w! NAME` says so when another program has made that file meanwhile. It
  said `Gone`.
- A save that an editor on a server gives up, because the server does not
  answer for two seconds, drops what was typed behind it. `:w! copy` and `:wq`
  typed in one go left with 0 and without the copy.
- `:1,2w!` over an edit of another editor says so, as `:w!` does.
- `:w` and `:bd` typed in one go on a server no longer say `abandon draft:
  Invalid`.
- `reovim server` no longer takes the socket of a server that still answers.
  It says so and ends, and the first one stays reachable with its unsaved text.
  `reovim --socket` does the same. A file at that name that is no socket stays.
  Without `--socket` the editor then takes a name of its own and starts.
- A file that another window changes without a rest opens over a slow link. The
  editor read its text again for each letter typed there, without an end.
- The row of a save that a silent server did not take keeps its reason in sight
  behind long file names. They filled the row; `:messages` has them whole.
- Tab offers no file name with a blank at its edge. `:w! ` and `:e` drop that
  blank, so they wrote or opened another file.
- The command language's `append` and `pour` into a file put their bytes behind
  what it has at that moment. `pour` cut off what another program had added
  since it began, and `append` could write over it. Neither reads the file any
  more, so a line is added to a long one at once. Where the disk fills up, they
  say how much got in; that part stays in the file.
- Tab behind `:w`, `:e` and the like completes one name, with the spaces in it.
  A second Tab behind a complete name began another: `:w ab`, Tab, Tab, Enter
  made a file named `abc other` and said `written`.

## [0.16.0-alpha.2] - 2027-01-01

A pre-release with two fixes over 0.16.0-alpha.1.

### Fixed

- `reovim cli watch` and other lines that follow leave at the first Ctrl-C
  when the server stops answering at that moment. They needed a second one.
- The command language's `append` and `pour` into an open Buffer add their
  bytes at its end and leave the rest alone. An edit that somebody made at the
  same moment was lost. One undo takes back one `append`.

### Known limits

- No copy of unsaved text is kept. It is lost when the editor is killed or its
  terminal window is closed, with `reovim FILE` too, and when the server of
  attached editors ends. Save often.
- `append` and `pour` into a file write back the whole file or later pieces.
  What another program writes to it at the same moment can be lost.
- `:w >> NAME`, `:w !cmd`, `:w $VAR/x` and `:w %.bak` take the words as a
  file name.
- Files of more than 64 MiB are edited in a Hex view (`:mount hex`), which has
  no Ctrl-F, Ctrl-D or search yet.
- Over a slow link a file takes long to open: about 14 s at 60 ms there and
  back.
- A window with `upstream=follow` that holds an edit neither follows nor
  reports the save of another window.
- The web client and the Python and TypeScript SDKs are not part of this
  release.
- Only Linux on x86_64 with glibc 2.39 or newer is tested.

## [0.16.0-alpha.1] - 2026-12-30

The first release of the rebuilt editor, and a pre-release: it is for trying
out. The release scope of v0.16 in `Documentation/README.md` is not complete.
It is a new program. Settings and modules of v0.14 do not carry over.

### Added

- A terminal editor with Vim keys: motions, operators, text objects, Visual
  modes, registers, macros, marks, folds, splits, tabs, branching undo and
  `:` commands. 953 cases are compared with Neovim, and none differs.
- One editor in one process (`reovim FILE`), or a server (`reovim server`)
  that several terminals attach to (`reovim tui`) and edit together.
- `reovim cli`, a shell on the running editor: its state, log, buffers and
  drafts are names to list, read, watch and write.
- Syntax highlighting with tree-sitter parsers, Markdown and notebook views,
  a Hex view, spelling, Git signs, a picker, a directory listing, key hints,
  a statusline and a bufferline.
- `reovim/init` in the config directory, read at the start.
- An archive for Linux on x86_64 with the editor and ten parsers.

### Known limits

- No copy of unsaved text is kept. It is lost when the editor is killed or its
  terminal window is closed, with `reovim FILE` too, and when the server of
  attached editors ends. Save often.
- The command language's `append` and `pour` into an open Buffer write back the
  whole text. An edit made between their read and write is lost.
- `:w >> NAME`, `:w !cmd`, `:w $VAR/x` and `:w %.bak` take the words as a
  file name.
- Files of more than 64 MiB are edited in a Hex view (`:mount hex`), which has
  no Ctrl-F, Ctrl-D or search yet.
- Over a slow link a file takes long to open: about 14 s at 60 ms there and
  back.
- A window with `upstream=follow` that holds an edit neither follows nor
  reports the save of another window.
- The web client and the Python and TypeScript SDKs are not part of this
  release.
- Only Linux on x86_64 with glibc 2.39 or newer is tested.
