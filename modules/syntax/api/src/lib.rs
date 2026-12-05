#![no_std]
#![forbid(unsafe_code)]
//! Syntax views compute over a server Buffer plus one Client's draft.
//!
//! ```
//! use reovim_syntax_api::{syntax, view};
//! assert_eq!(syntax::decl().api, "syntax");
//! assert_eq!(view::decl().methods[0].name, "tokens");
//! ```

extern crate alloc;

use reovim_sdk::declare;

/// Whether the syntax installer has a pinned parser for this language.
///
/// ```
/// use reovim_syntax_api::is_pinned;
/// assert!(is_pinned("rust"));
/// assert!(!is_pinned("made_up_language"));
/// assert!(!is_pinned("@queries"));
/// ```
#[must_use]
pub fn is_pinned(language: &str) -> bool {
    include_str!("../../parsers.tsv").lines().any(|row| {
        !row.starts_with(['#', '@'])
            && row.split_once('\t').is_some_and(|(name, _)| name == language)
    })
}

/// Maximum source bytes; positions must fit the parser's `u32` offsets.
///
/// ```
/// assert_eq!(reovim_syntax_api::SOURCE_BYTES, u64::from(u32::MAX));
/// ```
pub const SOURCE_BYTES: u64 = u32::MAX as u64;

/// Maximum language-name bytes, for example `rust`.
///
/// ```
/// assert!("rust".len() <= reovim_syntax_api::LANGUAGE_BYTES as usize);
/// ```
pub const LANGUAGE_BYTES: u32 = 64;

/// Maximum replacement bytes per edit; larger changes need several edits.
///
/// ```
/// assert!("hello".len() <= reovim_syntax_api::EDIT_BYTES as usize);
/// ```
pub const EDIT_BYTES: u32 = 65_536;

/// Maximum capture or node kind bytes, without a leading `@`.
///
/// ```
/// assert!("keyword".len() <= reovim_syntax_api::KIND_BYTES as usize);
/// ```
pub const KIND_BYTES: u32 = 128;

/// Maximum captures in one answer; overflow fails instead of truncating.
///
/// ```
/// assert_eq!(reovim_syntax_api::CAPTURES, 4096);
/// ```
pub const CAPTURES: u32 = 4096;

/// Maximum enclosing nodes in one answer; overflow fails atomically.
///
/// ```
/// assert_eq!(reovim_syntax_api::NODE_DEPTH, 256);
/// ```
pub const NODE_DEPTH: u32 = 256;

declare! {
    use crate::LANGUAGE_BYTES;

    /// `/module/syntax/open`: open a derived view over a server text
    /// Buffer, never its filesystem source or a Client's mirrored draft.
    /// A malformed language name is `Invalid`. A well-formed name without
    /// a usable parser is `Unsupported`.
    /// Each open makes an independent generation-1 unsettled view.
    /// Shared hosted jobs compile queries without callbacks or live view
    /// access. Reads admit and poll background parsing; tokens are empty until
    /// the first complete forest is installed. Initial parsing failures
    /// are sticky generation-1 read errors. The view
    /// holds a READ source handle while open, writes no source and
    /// creates no History. Source failures propagate; invalid UTF-8 is
    /// `Invalid`, more than `SOURCE_BYTES` is `NoSpace`.
    ///
    /// ```ignore
    /// use syntax.syntax
    /// syntax.open (syntax.at "/module/syntax/open") {source, language: "rust"}
    /// ```
    api syntax ver 1 {
        0 open(args: Open) -> Rd: WRITE;
    }
    record Open { source: Rd, language: utf8(LANGUAGE_BYTES) }
}

declare! {
    use crate::CAPTURES;
    use crate::EDIT_BYTES;
    use crate::KIND_BYTES;
    use crate::LANGUAGE_BYTES;
    use crate::NODE_DEPTH;

    /// A syntax view: READ queries and a WRITE draft-overlay operation.
    /// Read-only means the source is never edited; ordinary Write is
    /// unsupported. Clients hold their view handle until done with it;
    /// closing it retires the view. Offsets and lengths are UTF-8 bytes.
    ///
    /// `tokens` returns whole captures intersecting `[from,to)`, ordered
    /// by `at`, then outer before inner (longer first at equal `at`),
    /// then lexicographic `kind`. An empty range returns no captures.
    /// Names starting with `_` are predicate helpers and are omitted.
    /// Capture priority is `set! priority` metadata, defaulting to 100.
    /// Priorities are 0..=65535; invalid query values refuse highlights.
    /// Conceal and URL metadata are omitted from this token API.
    /// `from > to` or `to` past text end is `Invalid`.
    /// `node(at)` returns the enclosing ancestry innermost first, with
    /// parser node kinds, including anonymous and error nodes. A node
    /// encloses `at` in its half-open span; at EOF include nodes ending
    /// there, and include a missing zero-length node exactly at `at`.
    /// `at` past EOF is `Invalid`. Syntax errors are data, not failures.
    /// Each node includes MISSING and a child neighbourhood: the child on
    /// the selected-node path and its immediate previous/next siblings,
    /// in source order, at most three. The selected node has none. Before
    /// and after expose deduplicated valid grammar symbols from that
    /// node's parse and next-parse state. Recovery/invalid states report
    /// `available: false`; symbols are empty, not guessed. Symbols include
    /// named nonterminals and are parser facts, never owed-text policy.
    /// Incremental reuse may retain different states than a fresh parse;
    /// lookahead is not a canonical projection of source text.
    /// Bounds: 3 children/node, 256 symbols/state, 8192 child/symbol
    /// entries combined per answer, 2 MiB encoded. Overflow is `NoSpace`.
    /// At an insertion boundary, consumers may read the typed scalar's
    /// start to select the left leaf without changing half-open semantics.
    /// Capture names are semantic query names without `@`, never colours.
    ///
    /// `language(at)` returns the deepest parsed injected language;
    /// `node(at)` traverses only that tree. A missing injected parser
    /// leaves its parent authoritative. Positions stay source-relative.
    /// Included ranges are half-open; at EOF a child ending there wins.
    /// `tokens` combines host and injected captures, retaining overlaps
    /// and the ordering above. Child captures are clipped to included
    /// ranges before viewport filtering, as Neovim's highlighter does;
    /// whole fragments survive viewport intersection, never spanning gaps.
    ///
    /// `objects` projects `textobjects.scm` over the same forest. Within
    /// each match, repeated captures of one name become one enclosing
    /// interval, after offsets; absent optional captures are omitted.
    /// Whole objects intersecting `[from,to)` use tokens' ordering;
    /// duplicates from distinct matches remain. An empty range is empty.
    /// Kinds are capture names such as `function.inner`, without `@`.
    /// Trees without object queries contribute none; `Unsupported` means
    /// no intersecting tree has an object query. Malformed queries refuse.
    /// An evaluated query with no matches returns an empty answer.
    /// Objects remain whole intervals, including across included-range gaps.
    /// The injection and consumer contract lives in modules/syntax/TREE.md.
    ///
    /// `folds` projects `folds.scm` as whole adjusted `@fold` candidates
    /// intersecting `[from,to)`, ordered by start then descending length.
    /// Within each match, quantified captures use the first adjusted start
    /// and last adjusted end. Keep duplicates from distinct matches and
    /// single-line candidates; an empty range is empty. Do not split a
    /// candidate across combined injection gaps. Trees without the query
    /// contribute none; no intersecting query is `Unsupported`. Window
    /// fold levels, row deduplication, foldminlines/foldnestmax and closed
    /// state belong to Clients, not this projection.
    ///
    /// `indent` projects `indents.scm` for a zero-based source line. A final
    /// LF ends a line rather than starting another; empty text has line 0.
    /// A nonexistent line or zero width/tabstop is `Invalid`. `width` is
    /// the caller's positive effective shiftwidth (a Vim shiftwidth of 0
    /// resolves to tabstop); `tabstop` supplies uniform tab stops. No
    /// server/window option is read and variable tab stops are unsupported.
    /// Choose the innermost non-comment tree whose included ranges contain
    /// the line start, with the existing EOF rule; a missing query there is
    /// `Unsupported`, never a substituted parent query. Apply the pinned
    /// ancestor/capture metadata calculation using the source whitespace.
    /// Absolute alignment uses delimiter byte columns, as the donor does.
    /// Nonnegative `columns` is an indentation count; -1 is Vim's "keep
    /// current indent". Other negative results are preserved too: an
    /// incomplete Python break followed by a blank line gives -width
    /// (for example -4), not necessarily -1. Clients keep the existing
    /// indent for any negative value; it is not a negative space count.
    /// A present query with no advice gives 0. Arithmetic overflow is
    /// `NoSpace`; an indent ancestor walk is bounded by `NODE_DEPTH`.
    /// Both projections are implemented through their installed queries.
    /// Folds support the pinned bare `trim! @fold` directive; other trim
    /// forms and trimming repeated captures are `Unsupported`.
    /// Whole fold candidates are cached per generation. Computing them
    /// uses a foreground 4 ms / 8 ms cooperative window and returns `Busy`
    /// until complete, retaining query cursors and work across calls.
    /// Edits invalidate this cache; it is recomputed without incremental
    /// reuse. Capture and work bounds apply to the whole cached set;
    /// overflow is `NoSpace` even for a small requested range.
    ///
    /// Reads admit background work, observe completion and publish; they
    /// never advance parsing. Pending tokens use the last complete forest
    /// shifted through every edit, with `settled: false`. Positions and
    /// generation describe current text; syntax may be provisional.
    /// Unready highlights also keep tokens provisional after forest readiness.
    /// Clients paint without caching these answers as final. Completion wakes
    /// the hosted owner; its next read observes the result. A complete current
    /// forest publishes atomically. Exact node, object, language, fold and
    /// indent reads return `Busy` until ready; repeated reads can observe
    /// progress without token reads. Operators retain requests across frames.
    /// No read forces synchronous parsing. The native owned-work contract
    /// owns admission refusal, cancellation and library lifetime.
    ///
    /// Every answer carries this view's generation, starting at 1 and
    /// increasing once per change to its visible text, never wrapping.
    /// A no-op edit or acknowledgement of already-visible text keeps it.
    /// Result/depth/kind overflow is `NoSpace`, never a partial answer.
    /// Query work or match-limit exhaustion also returns `NoSpace`.
    /// Source/generation overflow is `NoSpace` and retains the last
    /// snapshot. Wire values outside declared bounds are malformed
    /// (`Invalid`). Edits validate bytes, spans, base and allocations
    /// synchronously and accept text atomically. A later parse failure
    /// is sticky for that generation: every read returns the error;
    /// no successful partial answer or generation rollback is allowed.
    /// The next edit or reopen retries; Clients omit syntax on failure
    /// and log once per generation. A rejected edit keeps text unchanged.
    ///
    /// `decorations` projects installed Plugin-owned `decorations.scm`
    /// queries as whole adjusted source intervals, preserving repeated
    /// captures without grouping. Completed viewport results shift through
    /// edits and can answer `settled: false` while exact work is pending;
    /// cold/outside retained coverage is `Busy`. Missing/malformed queries
    /// and bounds mirror folds. modules/syntax/DECORATIONS.md owns these
    /// cases, cache lifetime and the shared cooperative work window.
    ///
    /// `edit` replaces `len` bytes at `at` in the view alone; `base`
    /// must equal the generation after source refresh, else `Stale`.
    /// Invalid spans or split UTF-8 boundaries are `Invalid`. The Client
    /// pushes its pending draft changes before querying; the server
    /// never calls the Client back for bytes. The returned generation
    /// is the base for the next edit; a stale result must not be painted.
    ///
    /// Before queries/edits the view refreshes its server source. While
    /// an overlay exists, unchanged baseline bytes retain it; source
    /// bytes equal to the visible text acknowledge and drop it without
    /// a second generation bump. Any other source change makes the
    /// view `Stale` until reopened, preserving its overlay. The feeder
    /// pushes edits in draft order and refreshes the view after EVERY
    /// draft sync (Esc, capacity flush or any other flush), before
    /// pushing more. Coalescing across a sync is unsupported (`Stale`).
    /// Without an overlay, source changes replace the visible text.
    /// Source Gone/denial and other refresh failures propagate. Failed
    /// snapshots never become current. No source merging is implied.
    ///
    /// ```ignore
    /// use syntax.view
    /// view.tokens (view.at "/module/syntax/0") {from: 0, to: 12}
    /// ```
    api view ver 1 {
        0 tokens(range: Range) -> Tokens: READ;
        1 node(at: u64) -> Nodes: READ;
        2 edit(edit: Edit) -> u64: WRITE;
        3 language(at: u64) -> Language: READ;
        4 objects(range: Range) -> Objects: READ;
        5 folds(range: Range) -> Folds: READ;
        6 indent(args: IndentAt) -> Indent: READ;
        7 decorations(range: Range) -> Decorations: READ;
    }
    record Range { from: u64, to: u64 }
    record Capture {
        at: u64, len: u64, kind: utf8(KIND_BYTES), priority: u32
    }
    record Tokens {
        generation: u64, items: [Capture; CAPTURES], settled: bool
    }
    record Child {
        at: u64, len: u64, kind: utf8(KIND_BYTES), missing: bool
    }
    record Expected { available: bool, symbols: [utf8(KIND_BYTES); 256] }
    record Node {
        at: u64, len: u64, kind: utf8(KIND_BYTES), missing: bool,
        children: [Child; 3], before: Expected, after: Expected
    }
    record Nodes { generation: u64, items: [Node; NODE_DEPTH] }
    record Language { generation: u64, name: utf8(LANGUAGE_BYTES) }
    record Object { at: u64, len: u64, kind: utf8(KIND_BYTES) }
    record Objects { generation: u64, items: [Object; CAPTURES] }
    record Fold { at: u64, len: u64 }
    record Folds { generation: u64, items: [Fold; CAPTURES] }
    record IndentAt { line: u64, width: u32, tabstop: u32 }
    record Indent { generation: u64, columns: i64 }
    record Decoration { at: u64, len: u64, kind: utf8(KIND_BYTES) }
    record Decorations {
        generation: u64, items: [Decoration; CAPTURES], settled: bool
    }
    record Edit { base: u64, at: u64, len: u64, text: utf8(EDIT_BYTES) }
}
