# Theme data

Status: Experimental declarations in [chrome.rs](src/chrome.rs). No runtime
theme resource or mutable palette is installed by them. [sgr](../../../sdk/rust/src/sgr.rs)
owns semantic meanings/capture fallback; [look](../../../sdk/rust/src/look.rs)
owns packed paint bits. The drawer consumes resolved looks.

## Resource and records

A Client-owned `/self/dev/theme` offers theme.set(Theme) WRITE and
current() READ. Theme { name, meanings, captures } has a 64-byte UTF-8 name,
at most 256 meaning entries and 1024 capture entries. Entry { name, style }
has a 128-byte UTF-8 name and packed u64 look bits, not a semantic id.
A Plugin/user init changes themes through the public setter; no evaluator,
callback, new dependency or process-global mutable palette is required.

Meaning names map to the stable sdk sgr identities:

| Names | Identity / default look |
| --- | --- |
| selection, match | existing SELECTION / MATCH |
| blue, green, red, red_bold, bold, yellow, dim | existing Driver meanings |
| heading, emphasis, strong, code, quote, rule, link, fence, marker | existing decoration meanings |
| whitespace | WHITESPACE / DIM |
| number | NUMBER / DIM |
| number.current | NUMBER_CURRENT / BOLD |
| cursorline | CURSORLINE / background palette 236 |
| colorcolumn | COLORCOLUMN / background palette 236 |
| picker.selection | PICKER_SELECTION / INVERSE |

The additional UI identities are declarations; their runtime default
resolutions land with the theme consumer. Existing numeric meanings and
legacy Driver SGR output keep their identities and present behavior.
Capture names omit @; dotted names fall back to the nearest parent as
sgr::capture does today. Unspecified values use the sdk default. Unknown
capture roots resolve to no look. Meanings use the canonical names above;
unknown meaning names are Invalid.

## Replacement

A replacement validates all entries before changing state. Duplicate names
within a namespace, unknown meanings, invalid look bits or bounds fail
Invalid and preserve the current theme. Meanings and captures are separate
namespaces. Apply each theme over the sdk default, never the preceding
runtime theme, so omitted values cannot leak from a prior selection.

Preserve MARKER's HIDDEN behavior. HIDDEN is forbidden for every other
entry; it is conceal geometry, not an arbitrary color. Encoding follows look.rs: only its named attribute bits are accepted.
Each color uses kind 0 with value 0, kind 1 with palette index 0..255,
or kind 2 with a 24-bit RGB value; kind 3 and reserved attrs are Invalid.
A theme can change paint but cannot change glyphs, widths, wrapping or
source coordinates. Three-way blank glyph data remains the option owner's.

Accepted actual replacement emits Modify. The Client invalidates cached
resolution and redraws every region, including attached chrome. sgr owns
resolution; terminal and GUI adapters paint resolved bits. Avoid recompiling
syntax or asking providers to regenerate source ranges for a color change.

## Evidence boundary

Record/right/render tests prove declared transport. Runtime qualification
must switch default/alternate themes across all regions, retain old data on
invalid input, verify dotted fallback/HIDDEN and preserve Buffer bytes.
