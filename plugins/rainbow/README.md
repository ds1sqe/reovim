# Rainbow brackets

Rainbow is a Client looks provider. It returns semantic `rainbow1` through
`rainbow6` runs over unchanged source bytes. The [theme contract](../../clients/core/api/theme.md)
owns their colors. `:set norainbowbrackets` disables the provider for the
requesting window; `:set rainbowbrackets` enables it (the default). Option
ownership and scope follow [view options](../../clients/core/api/view-options.md).

For Rust, run `scripts/syntax-install.sh rust` from the checkout, then restart
the editor built from that checkout. This installs the syntax module, parser
and highlight queries. See the [parser installation guide](../../modules/syntax/README.md)
for other languages and installation paths.

Only settled `punctuation.bracket` captures (including dotted children)
produce brackets. ASCII `()[]{}<>` bytes are read at those capture positions;
source punctuation outside these grammar captures is never scanned. This
excludes ordinary strings, comments and comparison operators. An opener is
colored at its current depth immediately, even if its mate is offscreen or
missing. A closer is colored only when it matches the top opening; a stray
closer changes nothing.

[Window facts](../../clients/core/api/windows.md) select whole visible source
lines. Adjacent lines share a token query and stack. One cached ancestry
query seeds the first contiguous range; up to three more seed ranges after
closed folds. Seeds use delimiter-owning node kinds with validated opening
bytes. For Rust indices, macro definitions, token repetitions and restricted
visibility, the opener can follow other syntax. On a seed miss, Rainbow
replays settled bracket captures from the outermost such rule up to the
window. This prefix shares the visible bracket and depth budgets. Ambiguous
Rust patterns and error ancestry refuse the presentation. Cached seeds use
the Buffer identity, content and syntax generations, and viewport start.

A presentation inspects at most 512 bracket tokens, uses depth at most 64
and emits at most 4096 runs (the bracket limit is tighter). It covers at most
four contiguous ranges. Hitting a bound colors only the valid prefix and
reports a warning once per cached presentation. Later ranges remain plain.
Syntax's own atomic bounds can refuse an entire answer. Unsupported syntax
leaves the window plain; transient Busy/Stale and provisional tokens request
another frame, retaining only a settled answer for the same Buffer generation.
Pending or mismatched window facts return empty unsettled runs: row geometry
also collects runs and must finish before those facts can commit.

Buffer generation fences source reads before and after presentation work.
Syntax tokens and ancestry must agree on their own view generation; that
counter is independent of Buffer generation. A settled presentation is
cached by Buffer identity, generation and visible segments. Cursor, focus
and theme changes reuse it, resolving semantic colors in the drawer.

Injection resets are not implemented: the current syntax contract exposes
neither included ranges nor tree identity. One stack can therefore cross
injection boundaries within a contiguous range. In Rust macros, a window
starting inside an injected matcher can miss the outer macro's depth.
An injected invocation with error ancestry can leave its brackets plain.
Language owns the future
range contract; callers must not infer boundaries from capture spelling or
language names. Markdown host ancestry is never mixed into an injected
ancestry query. No Kernel, Language or window wire interfaces are added.
