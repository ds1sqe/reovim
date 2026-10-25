# View options and source rows

Status: Experimental contracts in [chrome.rs](src/chrome.rs). Number and
relativenumber have a Vim provider and TUI gutter; other options and the
row service remain declarations. [Chrome](chrome.md)
owns context/region lifecycle; [picker](picker.md) owns keymap bindings.

## Cells and mutation

The editing Plugin owns `/self/vim/options` today. Its existing five cells
retain their read-only text encoding and existing writers: set/init owns
options, bind owns bindings. New view options use that same owner rule.
Values have one editor scope retained across Buffer stays. Window-local
copies/override precedence require an explicit window contract.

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
No periodic source polling or Kernel settings mechanism is added.

| Name | Logical type | Default | Validation / meaning |
| --- | --- | --- | --- |
| number | bool | false | absolute source line number |
| relativenumber | bool | false | current absolute if number, else 0 |
| wrap | bool | false | wrap at usable editing width |
| linebreak | bool | false | whitespace breaks when wrap is on |
| cursorline | bool | false | cursor source line background |
| colorcolumn | [u64;64] | [] | unique 1-based columns <=u32::MAX |
| scrolloff | u64 | 0 | <=u32::MAX; effective min(value,rows/2) |
| list | bool | false | enable configured blank rendering |
| listchars | Listchars | below | three modes for each blank kind |
| signcolumn | utf8(8) | auto | auto, yes, no, number |
| foldlevel | u64 | 99 | <=u32::MAX; later fold provider |
| foldcolumn | u64 | 0 | 0..9; later fold rendering |

Defaults preserve the existing parity journey. Number gutter width is
max(4, digits + 1), including the separator, where digits is the decimal
length of the source line count. Subtract it before wrapping. This is
nvim’s default numberwidth: width grows from four to five at 1000 lines.
No numberwidth option is introduced. Relative numbers count logical source
lines; wrap continuation rows do not repeat numbers.
Narrow terminals clip the gutter to preserve at least one text column.
Sign/fold settings do not claim implemented signs/folds from declarations.

## Blank cells

Listchars { space, tab, lf, crlf } holds Blank { mode, glyph, style }.
Mode 0 uses ordinary whitespace rendering, 1 draws a dim glyph, 2 colors
only the blank's cell. Style is an sdk sgr meaning. Default mode is 1,
with glyphs `·`, `>-`, `$`, `^M` and WHITESPACE meaning; list=false keeps
them disabled. set translates its string syntax into this structured data.
Reject unknown modes, controls/newlines and zero-width glyphs. Space/LF/
CRLF glyphs use at most two display cells; tab has at most two glyphs,
first and continuation, each one display cell. Tabs fill existing 8-cell
stops. LF/CRLF use one or two virtual end cells; mode 2 colors one cell.
Source bytes never change. Visual selection's newline cell keeps its
existing nvim behavior. Theme changes affect paint, not glyph width.

## Screen-row motion

The drawer owns source/display mapping, using api::width, existing tab
stops, conceal and virtual-row rules. `j/k` remain logical-line motions.
`gj/gk` use source-bearing wrapped rows, retain wanted screen column and
preserve the resolver's operator/selection motion kind. Skip non-source
virtual rows; never land inside UTF-8. Linebreak prefers the last whitespace
fit, otherwise hard-wraps a long word. A wide scalar still advances when
the usable width is one cell. Kernel has no text/screen coordinates.

The editing window's layout child offers `rows.advance(Move) -> Position`
READ. This is the row-move operation; `advance` avoids Rust's move keyword.
Move { over, head, at, delta, want } names draft/revision, source byte,
signed row delta and wanted screen column. Position { cursor, top, want }
returns source-byte positions and retained intent; u64::MAX want means
end-of-line intent. Width/options/geometry changes invalidate mapping.
The service and drawer share one row builder. Over/head mismatch is Stale;
no silent logical fallback when wrap is enabled. With wrap off and no
mapping provider, retain today's path. The resolver applies the returned
position and owns motion/operator/selection semantics.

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
