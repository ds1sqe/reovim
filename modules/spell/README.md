# Spell dictionary Module

`/module/spell/open` accepts two authorized Source Resources containing a
UTF-8 Hunspell `.aff` and `.dic` pair. Both must offer Source 2; there is
no Source 1 fallback. The issuer handle stays open until the first READ open
of its lease succeeds. Size limits are checked before that open. Normal
cleanup errors propagate; a Close Unit confirms handle removal, not completed
owner cleanup. Universal cleanup under failure remains unqualified.
Successful load publishes one parsed language at `/module/spell/<lang>`,
with typed `check` and `suggest` methods.
The `.aff` source is limited to 1 MiB, the `.dic` source to 8 MiB. A word
is limited to 360 UTF-8 bytes and a reply to 16 suggestions. Limits fail
explicitly or set `truncated`; they never turn a valid spelling into false.

The same opener also offers `spell_personal/1`. Its `load` accepts authorized
`.aff`, `.dic` and Neovim personal-list Source Resources and publishes the
whole language only after all three pass their final read fences. The list
is bounded to 1 MiB and remains unchanged. This read-only profile accepts
UTF-8 words, blank and comment lines, `/encoding=utf-8` before words, and
the `=`, `?` and `!` flags. Backslashes are literal source characters,
including leading, internal, trailing, repeated and backslash-only words.
A backslash before the flag delimiter does not escape that delimiter; the
original backslash count and period order are preserved.
Rare words pass Boolean `check`; bad words
override base checks and suggestions. Personal membership uses explicit
forms from the source and generated aliases. Each spelling retains distinct
folded-pass and original keep-case records, including source capitalization,
flags and region predicates. Records follow Neovim's native flag order;
folded matching runs before keep-case matching with the accumulated result.
A plain lowercase good record precedes ordinary bad and rare records in
Fold. A folded bad vetoes an exact good, while an exact bad or rare can
override folded good. Natural
mixed-case originals use keep-case membership; their eligible uppercase
aliases retain the source's folded-record capitalization flags. Non-exact
entries generate bounded title and uppercase candidates under a fixed profile: Neovim 0.12.6 with utf8proc 2.12.0,
Unicode 18, default Latin1 spell flags, internal/keepascii case mapping and
non-CJK word rules without MIDWORD additions. The title starts at the first
spell-word cluster. Changed forms require both compatible source/query
capitalization and identical spell-folded spelling. Digits, Han and standalone
marks occupy word positions; punctuation prefixes are skipped. Uppercasing
letters does not always produce an admissible all-capitals word: `florb1`
does not admit `FLORB1`. Exact entries add no other form. The exact literal
key is selected first; otherwise terminal ASCII periods are removed one at
a time until the nearest declared form is found. A shorter
good spelling cannot override an explicitly matched bad or rare form. With
no matching personal form, the base dictionary decides.
An empty synthetic dictionary preserves engine intrinsic acceptance before
personal metadata, including empty/numeric inputs; `123/!` remains good.
Good and rare dictionaries generate correction candidates; the personal
classifier remains their membership authority. Engine candidates accepted
for the selected region stay unchanged. A rejected candidate can recover
already stored positive forms whose whole-string Unicode uppercase or
lowercase projections match. Projection equality selects corrections and
never creates accepted spellings. Retained alternatives and the shared
classifier filter every recovered key. Recovery preserves engine candidate
group order and visits ambiguous stored keys in lexical order, then removes
duplicates before the unchanged final 16-item/360-byte/truncation bounds.
Recovered forms can affect ranking; this does not promise every possible
correction. If the engine emits no related candidate, recovery adds none.
The synthetic dictionaries disable Hunspell's default word-break patterns.
`/regions=` declares at most nine distinct two-letter ASCII regions anywhere
in the list; letter case is normalized for lowercase query selectors.
Digits 1–9 on an entry select declared regions;
unmarked entries apply to all. `spell_query/1` classifies a word as `good`,
`rare`, `local` or `bad` for an explicit region, and filters suggestions
for that region. Scoped alternatives are evaluated for that query before
selecting the result: scoped good outside its region cannot erase another
bad or rare record. A region-miss record becomes good when the base accepts
the original query, before result selection; this preserves the selected
word API's base fallback. Its nearest-key period selection and base policy
are explicit word-query policies, not native text endpoint/cross-dictionary
competition. An empty region selects the union. A well-formed unknown
region reports `region_known=false` and uses the union; this is an explicit
fallback, not a claim of Neovim's warning behavior for unsupported regions.
The old `spell/1` methods continue to use the union. Unknown leading `/`
directives are ignored and never become words or suggestion candidates.
Successful loads may have warnings: read `spell_format/1` on the returned
language Resource to inspect them. Each ignored directive produces a warning
with its one-based physical line and code `ignored-directive`, in source
order; blank and comment lines count, including CRLF input. Reports belong
to that immutable language. Clean personal loads and base-only loads return
empty reports. Failed loads publish neither a language nor a report.
`warnings(first)` accepts a zero-based warning offset and returns at most
32 items plus `next`. Pass each nonzero `next` to retrieve all remaining
pages; zero means end. An offset equal to the warning count returns empty/end;
larger or unrepresentable offsets are Invalid. Warnings retain only line
numbers, bounded by the 1 MiB personal source limit.
Recognized `/encoding=` and `/regions=` headers keep their validation:
unsupported encoding, a UTF-8 encoding header after words, BOM, and word
whitespace, slashes or controls fail explicitly. Malformed UTF-8, regions
and flags are Invalid. Other Neovim personal-list syntax and arbitrary spell-language/options
profiles are not claimed. The fixed profile uses Neovim default Arabic
cluster joining. Phrase and text-span checking remain separate requirements.

This minor has no native path discovery or durable personal-list mutation.
The Spell 01 plan owns full format coverage, restart-safe add/bad,
English/Dutch parity and host/user discovery. The master plan owns Plugin
looks and prefix completion.
Spellbook 0.4.2 is an alpha engine candidate; its complex compound and PHONE
limits remain. Portable final linking, dictionary notices, full-size load
costs and the existing whole-product gates remain qualification requirements.
