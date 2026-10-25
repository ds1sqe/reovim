# Tree consumer contract

A syntax view is one Client draft's parsed snapshot. A forest is its root
parse tree and any injected child trees; every tree uses the original
snapshot's UTF-8 byte coordinates. The [view declaration](api/src/lib.rs)
owns wire types, generation fencing, range semantics and failure bounds.

`tokens` preserves `spell` and `nospell` together where they overlap.
The installed queries own word coverage; clients own spell-check policy.
A URL is not automatically `nospell`: most language queries only mark
comments `spell`. Inline Markdown gets comment spelling through HTML
injection; its code spans, links and entities carry pinned `nospell`.

## Injections and reads

`injections.scm` selects child-language content. Captured language names and
fixed `injection.language` metadata select installed grammars;
`injection.self` selects the containing tree's grammar. Multiple content
captures in one match form one document; `injection.combined` joins matches
of that pattern and language. `injection.include-children` includes child
text, otherwise child-node text is excluded. Apply query offsets first.

Child trees parse included ranges over the original source, without copying
content into a second Buffer or creating History. Edits update retained trees
and recompute injection groups; vanished children retire. Install a refreshed
forest atomically at the view's generation. No partial forest becomes current.

Cold open validates and allocates the source atomically, starting generation1
unsettled with no tree. Cold query compilation runs on one hosted worker;
it never calls the Kernel or Client, touches a view or blocks a read. Queries
publish atomically, colours first; needed unready queries keep reads pending.
Tokens contain no captures until the first complete
forest is installed. An initial parsing failure is a sticky generation1 read
error. No edited-empty-root tree is fabricated.

Reads share a per-view 4 ms parse slice, including injection matching and
child parsing. After a slice, the named 8 ms monotonic frame window prevents
another read from advancing that view; tokens remain unsettled and exact
reads return `Busy`. Edits do not reset this window. Cancellation is
cooperative:
a parser slice can overshoot its deadline until the next progress callback.
Keep the same parser, immutable input snapshot and old tree while resuming.
Later edits never discard progress. Coalesce them into one conservative
`TSInputEdit`; once the snapshot completes, shift its complete forest to
current coordinates and parse the current snapshot incrementally. During
continued editing that shifted forest supplies provisional colours; after
input stops, bounded reads catch up to the exact current generation. The
last complete forest is carried through every accepted edit by
`ts_tree_edit`. Pending token answers use that shifted forest, carry the
current generation and `settled: false`; syntax is provisional. Clients paint
it, cache only settled answers and request another frame until settled.
`node`, `objects` and `language` share the same slice window as tokens.
They return exact data when settled, otherwise `Busy`. Repeated calls make
progress without a TUI; an operator retains its request across frames until
it succeeds, fails or is cancelled. No read forces an unbounded parse.

An edit validates text, span, generation and allocation synchronously, then
accepts its text atomically. A failure discovered during deferred parsing is
sticky for that generation; every read returns that error, never a successful
partial answer or a rolled-back generation. The shifted fallback stays
private on error. The next edit or reopen retries from the retained complete
trees carried through all edits. Clients omit syntax and log once per failed
generation.
Injection matches retain their query-root dependency scopes. After an edit,
re-evaluate the edit range widened to touched or shifted injection scopes;
retain other matches,
including separate matches of a combined pattern. Offset directives retain a
conservative whole-view dependency. Cached records and range fragments are
bounded to 4096 each per view and share the query work budget. Tokens evaluate
only trees intersecting the requested viewport.

Missing injected grammars leave the nearest parsed ancestor authoritative;
a missing injection query contributes no children. Malformed or unsupported
query syntax returns `Unsupported`; resource exhaustion returns `NoSpace`.
The pinned C/Rust re2c injection predicates require extending the existing
regex subset before those queries can be enabled, rather than skipping them.

At most sixteen child nesting levels, 256 child trees and 4096 included ranges
belong to one view. Root depth is zero; the root is not a child tree. All
injection evaluation shares the existing 1,000,000-unit query work budget.
Skip a child whose language and ranges equal an ancestor, retaining the
parent and other children. These bounds protect
resources; they do not establish the 16 ms input-to-frame budget.

`language(at)` returns the deepest parsed included language at that byte.
`node(at)` returns ancestry in that same tree, innermost first; it does not
append ancestors from the host language. Both use half-open included ranges;
a child ending at EOF remains eligible there. Missing injected parsers return
the parent language and its nodes. Positions past EOF are `Invalid`.

`tokens(from,to)` combines captures from all parsed languages, keeping host
captures overlapping child content, and applies the declaration's global
ordering and result bound. Intersect each child capture with its included
ranges before viewport filtering; return whole resulting fragments. This
matches Neovim's highlighter and contributes no child tokens in gaps. Highlighting remains Client presentation policy.
Warnings for unavailable children must be bounded; input starts no installer,
process or network request. At most 256 distinct unavailable injected grammar
names are memoized per module lifetime; further unknown names return `NoSpace`.
An explicit root open can retry a failed parser after installation; a successful
load makes that grammar available at the next forest construction. Reload clears unavailable names.

## Text objects as query data

`objects(from,to)` evaluates `textobjects.scm` over the same forest.
It is a capture projection, like `tokens`; `node` remains the only structural
traversal. Node-kind mappings cannot replace query offsets, punctuation or
quantified captures. Each object is `{at,len,kind}`, with semantic capture
names such as `function.inner`, without `@` or paint priority.

Within each query match, apply capture offsets then aggregate repeated
captures of the same name to their enclosing interval. Do not merge different
matches. Omit absent optional captures and predicate helpers beginning `_`.
Return whole objects intersecting the requested half-open range; an empty
range returns none. Sort by start ascending, length descending, then kind;
retain duplicates from distinct matches. Existing capture/kind bounds apply,
and overflow returns `NoSpace`, never truncated success. Skip trees with no
object query; return `Unsupported` only when no intersecting tree has one.
A present malformed query fails loudly. An evaluated query with no matching
objects returns an empty answer. Objects remain whole source intervals,
including across gaps in combined documents; do not clip them into fragments.

Queries and grammars remain pinned in [parsers.tsv](parsers.tsv), with
installed inputs listed by [query-closure.tsv](query-closure.tsv). Many
languages lack particular inner/outer captures. Absence is not permission to
invent a substitute capture; the consumer decides its fallback.

## Folds and indentation as query data

`folds(range)` and `indent(IndentAt)` are declared READ projections over this
same forest. Folds evaluate the pinned `folds.scm` through the existing
query evaluator and synchronized Client syntax child. Indentation evaluates
the pinned `indents.scm`. The [view declaration](api/src/lib.rs)
owns their records, coordinates and bounds. Fold queries load lazily on the
existing compiler worker; readiness yields `Busy` without blocking a read.
The pinned bare `trim! @fold` removes trailing blank lines. Other trim forms
and trimming repeated captures are refused; no unsupported directive is skipped.

Folds are whole adjusted `@fold` query candidates, with quantified captures
grouped per match. Duplicates and single-line candidates remain. Chrome owns
conversion to row intervals and levels, equal-row deduplication,
foldminlines/foldnestmax, closed state, hiding rows and fold summaries. The
fold corpus acceptance compares levels per line with Neovim's `foldexpr`:
that level derivation runs in the test harness over the returned candidates,
not in this Module. This preserves query facts without baking a window's
options or foldexpr's lossy start encoding into the syntax contract.

Each view caches the whole candidate set for its current generation.
Computation shares parsing's cooperative 4 ms / 8 ms window, retaining the
query cursor and work budget across reads; until complete, `Busy` returns
no partial result. Ready reads only filter the cache by viewport. An edit
invalidates it; recomputation currently uses no incremental reuse. Capture
and work limits bound the whole cached set, so overflow returns `NoSpace`
even for a small viewport. Close and forest replacement cancel progress.

Indentation is the pinned indents query's ancestor/metadata calculation for
one source line, with positive effective width and uniform tabstop supplied
by the caller. It uses source whitespace and donor delimiter byte columns;
it reads no server/window options. Signed advice preserves both -1 (Vim's
keep-current-indent result) and other negatives from incomplete syntax.
Clients retain existing indentation for any negative result. A missing query
is explicit `Unsupported`, distinct from a present query's zero advice;
never invent or substitute a query. The selected non-comment tree must
actually include the line start, so a combined child does not advise a gap
merely because its root span crosses it.

Indent gathers query facts for the current/previous starting node's bounded
ancestor chains and error-alignment children. The pinned rooted patterns
need no whole-file capture map or cache. Per-kind metadata follows query
order, preserving node identity and the eight donor capture families.
It forwards `kind-eq?` predicates and match-wide indent settings; unknown
captures/settings are errors. Advice is recomputed for the supplied options.

Both reads follow the existing exact-read generation/Busy/slice rule above,
including query readiness and sticky parse failures. Existing forest, closure,
query-work and match bounds remain; folds reuse the capture answer bound and
indent walks reuse the node-depth bound. Exhaustion fails atomically, with no
partial result. A bounded calculation is not evidence of the 16 ms frame
budget: actual evaluation and input-to-frame measurements belong to the
implementation journeys. Chrome's drawing and edit policy remain Clients'.

[Decorations](DECORATIONS.md) uses Plugin-owned `decorations.scm` files.
It mirrors folds' absent/malformed-query `Unsupported`, valid-empty result,
and allocation/capture/match/work `NoSpace` cases. Like tokens, completed
viewport captures shift through edits and carry `settled: false` until ready.
[Markdown](../../plugins/markdown/src/lib.rs) leaves source plain without its
grammar and has no fallback parser.

## Draft owner, Vim and host

Each draft has one synchronized view. Its `syntax` child forwards the
[READ projections](api/src/lib.rs); `tokens` aliases the token read.
Neither exposes WRITE edit: overlay feeding and generation reconciliation
stay private to the draft owner. All reads use the same visible draft,
lifetime, event invalidation and generation fences as the existing cache.

The no_std Vim engine requests an object, its host reads through the declared
Client syntax child, and the engine resumes with checked ranges. No engine
borrow spans the external call. The request retains an epoch, cursor or
selection bounds, capture name and count; stale answers cannot operate on
another text state. Returned spans must fit current UTF-8 draft boundaries.
The host owns calls, the engine owns operator/count/selection behavior;
neither parses or opens a separate syntax view. Selection is independent of
the painted viewport, so a large enclosing function remains selectable.

Inner/around key families map f to function, c to class, a to parameter,
o to conditional, l to loop and / to comment. Counts select successive distinct
enclosing ranges. Repeating an object in Visual mode requires strict enclosing
growth, including `vaf` then `af`. Markup `it`/`at` and `i<`/`a<` prefer
nodes of the innermost language.
Other existing bracket and quote objects retain Vim's text behavior.

Missing view/query or absent capture falls back to existing text-only objects
where defined (words, bracket scans, quotes, paragraphs). Unknown semantic
objects leave text unchanged. Failure/staleness never applies an unvalidated
range. Before resuming, the host checks its draft mirror against the accepted
Client draft; a changed draft cancels the request and refreshes the mirror.
Query refusal cancels the command while preserving accepted text and the
editor. The draft owner retains authority for reopening and retrying syntax.

## Node facts and pair ownership

`node` remains the structural read. Each ancestry node includes its MISSING
flag and a child neighbourhood: the direct child on the selected-node path
and its immediate previous/next siblings, in source order, at most three. The
selected node has none. Each child carries its span, kind and MISSING flag.
This defines a complete neighbourhood projection, not a truncated child list.
Its `before` and
`after` list deduplicated valid grammar symbols from tree-sitter's parse and
next-parse states, including named nonterminals. State zero (recovery), invalid
states and the unknown-state sentinel answer `available: false` with no
symbols. These are parser facts, never promises of an owed delimiter.
The [declaration](api/src/lib.rs) owns wire and combined answer bounds.

Missing nodes alone are insufficient: incomplete Rust angles and Python
strings can be ERROR without a missing closer; HTML `<p` can recover with
MISSING `/>`. Scanner terminal names do not contain dynamic delimiter text.
Read the typed scalar's start to select its left leaf at an insertion boundary,
including within a fence; existing half-open `node(at)` semantics stay intact.

The [Client pairs Plugin](../../plugins/pairs/README.md) owns fallback pairs,
tentative angle policy, markup name synthesis and quote promotion. It uses the
Client draft's READ syntax child and its normal insert transaction. Kernel,
Runtime and this Module own neither key handling nor generated suffix edits.

Current pair limitation: the owned tentative HTML end tag can hide implicit
closure. `<br></br>` is parsed as an ordinary element; at the typed `>` and
just after it, its valid-symbol facts match `<p></p>`. The pairs Plugin cannot
infer void closure honestly from that current tree, and can retain `</br>`.
No void-name table or hypothetical parse is used; generic void-tag handling
is not supported by this pair implementation.
