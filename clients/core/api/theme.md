# Theme data

Status: Experimental, implemented at `/self/dev/theme` by Client Dev.
[Declarations](src/chrome.rs) own transport;
[sgr](../../../sdk/rust/src/sgr.rs) owns per-Client resolution and fallback;
[look](../../../sdk/rust/src/look.rs) owns packed paint and composition.
The TUI caches one palette and sends resolved looks to its adapter.

## Resource and records

A Client-owned `/self/dev/theme` offers theme.set(Theme) WRITE and
current() READ. Theme { name, meanings, captures } has a 64-byte UTF-8 name,
at most 256 meaning entries and 1024 capture entries. Entry { name, style }
has a 128-byte UTF-8 name and packed u64 look bits, not a semantic id.
A Plugin or user init changes data through the public setter. No evaluator,
callback, dependency or process-global mutable palette is introduced.

Read-only children `default` and `alternate` encode Theme records. The
empty default record selects SDK defaults; alternate holds explicit
replacements. `:colorscheme NAME` reads one of these records and calls the
same setter; without a name it reports the current name. Invalid names
report E185. Fipe can supply its own record, including from sourced init:

```fipe
use client.theme
theme.set (theme.at /self/dev/theme) "custom" [
    theme.Entry { name: "number", style: 1 }
] []
```

Here style 1 is packed BOLD. Themes change paint, not text or geometry.

## Names and default groups

Meaning names map to stable SDK sgr identities. Driver identities and
ANSI decoding stay fixed; a Client palette resolves their presentation.
IDs 25–28 belong to diagnostics; region identities begin at 29.

| Canonical name | Default source |
| --- | --- |
| selection, match, incsearch | nvim Visual, Search, IncSearch |
| folded | nvim Folded, closed fold summary and fill |
| foldcolumn | nvim FoldColumn, fold gutter |
| rainbow1..rainbow6 | Tokyonight night: blue, magenta, cyan, green, orange, yellow |
| blue, green, red, red_bold, bold, yellow, dim | fixed Driver ANSI meanings |
| heading, emphasis, strong | nvim Title, @markup.italic, @markup.strong |
| code, quote, rule, link, fence | nvim @markup.raw, @markup.quote, @markup.environment, @markup.link, @markup.raw.block |
| marker | HIDDEN, preserved under every palette |
| whitespace, number, number.current | nvim Whitespace, LineNr, CursorLineNr |
| cursorline, colorcolumn | nvim CursorLine, ColorColumn |
| picker.selection | nvim PmenuSel |
| diagnostic.error, diagnostic.warning, diagnostic.information, diagnostic.hint | nvim DiagnosticUnderlineError/Warn/Info/Hint |
| normal, statusline | nvim Normal, StatusLine |
| bufferline, bufferline.current | nvim TabLine, TabLineSel |
| minibuffer | nvim MsgArea |
| picker | nvim Pmenu |
| panel.background, panel.title | [placed tool windows](places.md) |
| notification, whichkey | nvim NormalFloat |

No inactive status or floating border is invented without a region that
uses it. The bufferline supplies the current tab's semantic span.
Capture names omit @ and fall back through dotted parents. Nonempty UTF-8
groups may not contain whitespace or controls. Unknown
unmapped roots resolve to no look; explicit custom capture entries may
supply one. Metadata none/spell/nospell/conceal remains unset.

Rainbow slots use the Tokyonight night palette; they remain semantic meanings
that a Client theme may override independently. Unknown slot names are invalid.

Other default RGB values/attributes come from nvim v0.12.6 `nvim_get_hl`, retained
in [the capture](../../../sdk/rust/tests/fixtures/default-theme.json).
Diagnostic groups retain their captured attributes and sp colours in the
fixture; this nvim build reports underline for these four groups.
The current look encoding has no undercurl or special-colour field, so the
default uses UNDERLINE and leaves text foreground unchanged.
The generated SDK table maps exact Normal fg/bg to explicit terminal
default fields. Other colours remain captured RGB. The existing terminal
adapter emits RGB SGR; this adds no downgrade path for terminals without
truecolour support. Their handling of those sequences remains terminal-owned.

## Validation and replacement

Validate every entry before replacing state. Duplicate names within a
namespace, control characters in the display name, unknown meanings, invalid
look bits or bounds fail Invalid and
preserve the entire current record. Meanings and captures are separate
namespaces. Omitted entries use the SDK defaults, never the preceding
runtime palette. Capture overrides do not turn metadata into paint.
A refused setter invoked through Vim/Fipe enters its ordinary error/message
stream, which the notification Plugin consumes.

Only named look attributes are accepted. HIDDEN is forbidden outside marker;
marker must retain HIDDEN. Each colour is kind 0/value 0 for unset,
kind 1/index 0..255 for a palette colour, kind 2 for a 24-bit RGB value,
or kind 3/value 0 for explicit terminal default. Other values are Invalid.
Explicit default draws SGR 39/49 and replaces a lower colour through
look::over; unset preserves the lower field. Attributes accumulate.

An actual accepted replacement emits Modify. The TUI watches that resource,
rebuilds its resolution cache once and paints every region on the next frame.
A repeated identical record emits nothing. Source bytes, row mapping and
syntax captures remain unchanged; no syntax compilation is requested.

Region base fields compose below their spans. Source Plugin looks and
syntax captures share their existing priority order, with Plugin looks first
on a tie and lexical capture order retained. View spans paint above both;
[syntax](../../../modules/syntax/README.md) owns that order. MARKER's HIDDEN
accumulates under tokens. A higher-priority Plugin can override their ink.
Styled status uses the existing full-grid Screen.lines/runs representation;
no display ABI or Frame field changes are needed.
