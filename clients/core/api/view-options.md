# View options and source rows

Status: Experimental contracts in [chrome.rs](src/chrome.rs). Vim owns
numbering and presentation option cells; the TUI draws them and provides
the source-row service. [Chrome](chrome.md)
owns context/region lifecycle; [picker](picker.md) owns keymap bindings.

## Changing options in Vim

`:set wrap` turns wrapping on. `:set nowrap` turns it off. `:set wrap!`
and `:set invwrap` toggle it. `:set wrap?` reports its value and
`:set wrap&` restores the built-in default. A value option accepts
`NAME=VALUE`. Its bare name also queries it. Bindings that run a single
toggle show its current and next values in which-key. `:set colorscheme!`
cycles the installed presets. A custom current scheme starts at the first
preset.

`:options` and `<Leader>uo` open a read-only list below the file. Move to
an option with ordinary Vim motions or search. Press `x` to toggle a
boolean, cycle the colour scheme, or edit a value on the command line.
Submitting that line previews the value in the original window. Escape
inside the prompt cancels typing. In the list, Enter keeps the preview.
Escape, `q`, or closing the list another way restores each previewed
setting while it still holds the value the preview wrote. The window and
its inherited defaults are compared independently. A later preview keeps
an intervening change as the value to restore. If the origin closes,
`:set` in the remaining list applies to the current window.

## Cells and mutation

The editing Plugin owns `/self/vim/options` today. Its existing five cells
retain their read-only text encoding and existing writers: set/init owns
options, bind owns bindings. New view options use that same owner rule.
Values are window-local and retained across Buffer stays. On opening Markdown
or a Git commit, merge, tag, notes or edit-description message, wrap and
linebreak default to on. Other files use the session defaults. Setting either
option interactively overrides that option for the window across Buffer stays
and updates its session default. Splitting copies those overrides. Init sets
the session defaults for non-prose files. Use `:set nowrap` or `<Leader>tw`
to turn wrapping off in a prose window. This choice lasts for that window.
Copy/override precedence follows the [window contract](windows.md).

Context.options points to a source offering `view_options.snapshot()` READ.
It returns coherent Values. Actual accepted changes emit Modify on both
the changed cell and options container. The drawer watches the bound
source, reads once at bind/change, and caches values between frames.
Invalid changes preserve the previous value; redirects remain refused.
Unsupported providers bind NONE, with existing drawing behavior retained.

New scalar cells are canonical bool `0\n`/`1\n` or decimal unsigned plus a
newline. colorcolumn is comma-separated text; listchars is encoded
Listchars. The snapshot carries typed values independent of those text
formats. Values.break_words reads the unchanged linebreak option cell:
linebreak and list share a shorthand letter, which Fipe spec 03 refuses.
Values.hide_markers carries conceal so its Fipe shorthand is distinct from
cursorline. Values.paint_brackets carries the rainbowbrackets option.
No periodic source polling or Kernel settings mechanism is added.

| Name | Logical type | Default | Validation / meaning |
| --- | --- | --- | --- |
| number | bool | false | absolute source line number |
| relativenumber | bool | false | current absolute if number, else 0 |
| wrap | bool | false | wrap at usable editing width |
| linebreak | bool | false | whitespace breaks when wrap is on |
| breakindent | bool | true | align continued text under its source indent or list/quote body |
| showbreak | utf8(4) | ↪ | empty or one printable scalar of display width one |
| indentguides | bool | true | blank-cell indent guides, per window |
| rainbowbrackets | bool | true | syntax bracket nesting colors, per window |
| conceal | bool | true | hide Markdown markers off the cursor line |
| syntax | bool | true | paint syntax tokens in the window |
| cursorline | bool | false | cursor source line background |
| colorcolumn | [u64;64] | [] | unique 1-based columns <=u32::MAX |
| scrolloff | u64 | 0 | <=u32::MAX; effective min(value,rows/2) |
| sidescrolloff (siso) | u64 | 8 | <=u32::MAX; horizontal context in text cells |
| list | bool | false | enable configured blank rendering |
| listchars | Listchars | below | three modes for each blank kind |
| signcolumn | utf8(8) | auto | auto, yes, no, number |
| foldlevel | u64 | 99 | <=u32::MAX; close deeper source folds |
| foldcolumn | u64 | 0 | 0..9 fixed cells left of signs/numbers |
| tabstop | u64 | 8 | 1..256 source display cells per tab stop |
| shiftwidth | u64 | 8 | 0..256 shift cells; 0 uses tabstop |
| foldmethod | utf8(8) | marker | marker, indent or syntax |
| foldignore | utf8(256) | # | no control characters; indent source only |

Rainbow uses the installed parser for the file's language. For Rust, run
`scripts/syntax-install.sh rust` from the checkout and restart the matching
editor. See the [parser installation guide](../../../modules/syntax/README.md).

Defaults preserve the existing parity journey. Number gutter width is
max(4, digits + 1), including the separator, where digits is the decimal
length of the source line count. Subtract it before wrapping. This is
nvim’s default numberwidth: width grows from four to five at 1000 lines.
No numberwidth option is introduced. Relative numbers count logical source
lines; wrap continuation rows do not repeat numbers.
Narrow terminals clip the gutter to preserve at least one text column.
Signs reserve one cell before the number gutter: yes always, auto when a
provider returns a mark for the prospective source viewport, no never.
The highest priority valid Sign wins per source line; ties preserve provider
discovery order. Only the first wrapped row has its mark. Virtual and wrap
continuation rows retain blank sign columns. Row motion uses the last drawn sign
geometry. Glyphs are one non-control width-one scalar and look is a theme
meaning. Sign records never enter Buffer bytes. In number mode a sign replaces its source line's number label without
another column; unmarked lines retain numbers. Without number or relative
number it behaves as auto. Gutter clicks map to source line starts, never
an interior column.

Foldlevel/foldcolumn have set, query (?) and default reset (&), including
fdl/fdc aliases. Their window copies and remembered Buffer places follow the
[window contract](windows.md). Changing foldlevel recomputes closed policy;
explicit zc/zo/za overrides survive until the next level change. New candidates
deeper than foldlevel start closed. zM sets 0; zR sets maximum source depth.

Foldcolumn reserves its fixed width before signs and numbers. Open starts
show -, closed folds +, bodies │, with the theme's foldcolumn meaning.
When nesting exceeds width, the deepest visible start occupies the last cell
and ancestor bodies occupy preceding cells. Wrap continuations and virtual
rows have blank fold columns. A +/- click resolves its exact candidate through
pointer_rows.fold and the editing owner toggles it at its header. Body and
blank cells keep ordinary gutter hit behavior. Narrow layouts preserve a text
cell, clipping later gutters first.

Tabstop and shiftwidth are real window settings, with ts/sw aliases,
query (?) and default reset (&). Source painting, tab/list expansion,
virtual/source row geometry, pointer and wanted columns use tabstop.
Line/visual/block shifts use shiftwidth and generate noexpandtab whitespace
at tabstop boundaries. Copied windows then change independently. Client-owned
chrome labels keep their independent eight-cell formatting. Autoindent copies
source whitespace; no equal/indent operator is introduced here.

Foldmethod and foldignore have fdm/fdi aliases, query and default reset.
Changing the source drops its work incarnation; options and source edits
retarget normal preparation. Marker remains the default. The
[Vim fold owner](../../../plugins/vim/folds.md) defines indentation levels,
ignored lines and work bounds; clients consume its retained snapshot.

## Blank cells

Listchars { space, trail, tab, lf, crlf } holds Blank { mode, glyph, style }.
Mode 0 uses ordinary whitespace rendering, 1 draws a dim glyph, 2 colors
only the blank's cell. Style is an sdk sgr meaning. Default mode is 1,
with glyphs `·`, `·`, `>-`, `$`, `^M` and WHITESPACE meaning; list=false keeps
them disabled. Trail defaults to mode 0 and wins over space on trailing
spaces when enabled. set accepts comma-separated kind:glyph entries;
space, trail, tab, eol (or lf), crlf name the kinds. A value of none selects
mode 0, color selects mode 2; any accepted glyph selects mode 1.
An invalid entry leaves the whole previous Listchars unchanged.
Reject unknown modes and controls/newlines. Non-tab glyphs are one scalar
of current api::width 1 or 2; tab has at most two glyphs,
first and continuation, each one display cell. Tabs fill the window tabstop. LF/CRLF use one or two virtual end cells; mode 2 colors one cell.
Known shared-width gap: api::width currently counts combining marks and
ZWJ as one, so this validation does not claim full zero-width rejection.
The owner is grapheme clusters across api::width, the TUI cell/style grid
and Vim motions; fixing the table alone would leave byte boundaries and
cell attachment inconsistent. This task retains the agreed scalar fallback.
Source bytes never change. Visual selection's newline cell keeps its
existing nvim behavior. Theme changes affect paint, not glyph width.

## Screen-row motion

The drawer owns source/display mapping, using api::width, existing tab
window tab stops, conceal and virtual-row rules. `j/k` remain logical-line motions.
`gj/gk` use source-bearing wrapped rows, retain wanted screen column and
preserve the resolver's operator/selection motion kind. Skip non-source
virtual rows; never land inside UTF-8. Linebreak prefers the last whitespace
fit, otherwise hard-wraps a long word. A continuation displays showbreak
in the dim role where a number would appear, or in the first text cell.
Breakindent measures visible indentation, including tab stops and nested
list or quote prefixes. The mark shares that indent. Both leave room for
source text. Screen columns and pointer hits include the prefix. A hit in
the prefix lands at the start of the continued text. A wide scalar still
advances when the usable width is one cell. Kernel has no text/screen
coordinates.

The editing window's layout child offers `rows.advance(Move) -> Position`
READ. This is the row-move operation; `advance` avoids Rust's move keyword.
Move { over, head, at, delta, want } names draft/revision, source byte,
signed row delta and optional wanted screen column. Move.want is a bounded
sequence of at most one: empty infers the current row column from at;
one value retains that screen column. Position { cursor, top, want }
returns source-byte positions and concrete retained intent; u64::MAX means
end-of-line intent. Width/options/geometry changes invalidate mapping.
A read-only draft has no History; head then names its content generation.
The service and drawer share one row builder. Over/head mismatch is Stale;
no silent logical fallback when wrap or folds require projected geometry.
After a direct draft change, the normal editing-owner turn must prepare its
[fold snapshot](folds.md) before row reads can succeed; a current head alone
is insufficient. Reads return Stale until ready and never advance the owner.
With wrap off the drawer retains a left display column per editing window.
It follows the cursor with sidescrolloff cells of context where space permits.
A cut edge displays a dim ‹ or › in its text cell. A partial wide glyph
leaves a blank. At narrow widths the cursor glyph takes precedence.
Wrapping or rebinding the window clears the left column.
With wrap off, no closed folds and no mapping provider, retain today's path. The resolver applies the returned
position and owns motion/operator/selection semantics.

Client composition calls window.layout(provider) once at assembly. The Host
refuses this method for every Plugin caller; ordinary paint/clear retain
their existing WRITE rights. Dev owns the layout child and forwards its
rows.advance to the bound provider. A second binding is Busy; a provider
without the rows declaration is Invalid; unbound advance is Unsupported.
The provider is installed by Tui::open and retained for the Client lifetime.

View.top remains a byte offset and may name a wrapped-row boundary. Window
and display records stay unchanged. A provider must revalidate current
revision/geometry before publishing a result and preserve input on Stale
through its normal bounded continuation path.

## Verification boundary

A retained nvim probe at width 80 over a 300-character line gives wrap gj
cursor [1,80], nowrap gj [2,0]. Existing gj-cursor, gj-d-col0 and
gk-d-charwise corpus journeys own their cursor/operator expectations and
remain unchanged. The wrapped probe must join the executable parity corpus
with the row implementation; declarations alone cannot make that case pass.
Test tabs, wide/UTF-8 scalars, linebreak, operator kind, resize, narrow rows,
blanks, gutter width and stale mapping. Measure wrap over the 40 KiB fixture
against the same 16 ms endpoint; these declarations do not prove latency.

## Focus

The Client exposes these booleans under `/self/dev/display/0/options`, all
on by default. Vim reads and sets the same values through `:set`.

- `autoresize` (`<Leader>ta`) fits a newly focused tile to 62% of the file
  area on each shared axis, rounded to the nearest cell. Dividers count,
  tools and chrome do not. The nearest divider gives first. Skip an axis
  if any other tile would have less than 40 columns or 10 rows on it.
  A counted split keeps its size. A manual size lasts until another tile
  takes focus. A round trip through a tool or float preserves the size.
  Zoom takes precedence. Enabling fits immediately, disabling keeps sizes.
- `focuscolumns` (`<Leader>tf`) hides sign and colour columns on unfocused
  tiles without changing their options. Tools and floats are unaffected.
- `autozoom` (`<Leader>tz`) temporarily widens the focused tile after
  150 ms without keys or cursor movement. With wrap off, the TUI measures
  the cursor line or the widest row of its Markdown pipe table, including
  gutters and scrollbar. After focus growth it takes spare columns from
  nearby tiles first, then the whole file area, hiding the side only if
  necessary. The bottom tool keeps its rows. The status shows `zoom` only
  during enlargement. Resting on shorter text restores the normal layout.
  Focus changes, wrap and disabling restore it immediately. Manual zoom
  wins. Explicit sizing ends enlargement until rest on another line or
  table. The TUI never reinstalls old weights or reopens tools.

`upstream` in the same place is `ask`, `follow` or `keep`: what this Client
does when another one has changed a text it shows. A write of any other value
is `Invalid`. See `apps/reovim/saving.md`.

`/self/dev/display/0/info/manualsize` counts successful resize, fit, share
and equalize commands in read-only decimal, including unchanged sizes.
