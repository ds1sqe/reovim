# Markdown decorations

From the Reovim source checkout, install the Markdown block and inline
grammars along with any languages you want highlighted in fences.

```sh
scripts/syntax-install.sh markdown markdown_inline rust
```

The installer builds the syntax module and installs the requested pinned
parsers and queries under `$XDG_DATA_HOME/reovim`, defaulting to
`~/.local/share/reovim`. Restart the editor from this build after installing.
The `reovim` on your PATH may be another build.

Markdown stays editable as plain source without the module. See the
[syntax installation guide](../../modules/syntax/README.md) for overrides.
