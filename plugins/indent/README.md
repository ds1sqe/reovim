# Indent guides

A looks Driver over Buffer text. Load `reovim_plugin_indent::boot()` as
`indent`; discovery creates each Buffer's `looks` child lazily. It owns no
region, input handler or tick. Source bytes and editing positions are unchanged.

The Client's [window facts](../../clients/core/api/windows.md) supply committed
cursor, folded pre-decoration source superset, generation and window-local options without executing Vim.
Guides use actual leading spaces and tabs, expanded by tabstop; shiftwidth 0
uses tabstop. A blank line inherits the maximum nearest visible nonblank
indentation. Where those neighbours disagree or are missing, Language indent
advice may resolve it. At most two such advice queries run per presentation;
pending exact advice omits that blank's guides and requests continuation.
Missing Language support keeps the whitespace-derived surrounding level.

Guides are `│` in the theme's whitespace meaning, at each shiftwidth level.
They use the shared blank-cell Overlay projection: no text is covered, no
cells are inserted, and pointer/cursor geometry is unchanged. Closed folds
are excluded by window facts; wrap clips guides to their source display cells.

The window-local `indentguides` option defaults on; `set noindentguides`
disables it. Split windows retain independent tabstop, shiftwidth and toggle.
Parity configuration disables guides explicitly.

Each presentation inspects at most 64 KiB, emits at most 256 guides and accepts
at most depth 32. Exceeding a named bound returns NoSpace instead of pretending
to produce a complete answer. Reads revalidate the Buffer generation.
Settled output is cached by immutable window facts; closing/unloading clears
owned nodes and cached output. Language parsing remains its existing owner's
responsibility; this Plugin never parses locally or schedules background work.
