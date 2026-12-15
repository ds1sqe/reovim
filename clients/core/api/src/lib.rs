#![no_std]
#![forbid(unsafe_code)]
//! What the Client's own Driver and the Plugins over it both spell.
//!
//! `/self/dev` holds the Client's devices as cells: the keyboard is a
//! stream of [`keyboard::Press`], a region is asked how big it is with
//! [`window::Size`] and answers a [`window::View`], and
//! [`open::Ask`] is what a Plugin asks its Client to show. The
//! declarations are here, beside neither side, as modules/text/api
//! stands beside modules/text: a Plugin links this and never the
//! Client.

extern crate alloc;

pub mod chrome;
pub mod directory;
pub mod filetypes;
pub mod folds;
pub mod notation;
mod outcome;
pub mod reference;
pub mod windows;

use reovim_kernel_interface::Rd;
use reovim_sdk::declare;

use diagnostics::Diagnostic as RuntimeDiagnostic;

/// The rd of nothing: what [`open::Ask`]'s `target` and
/// [`window::View`]'s `over` hold where there is no rd — a region over
/// a file that is not on disk, a Plugin that has shown nothing yet.
///
/// No tree gives it out: the server counts rds up from 0 and a Client
/// from its own base, and the root itself is `Rd(0)`, which a region
/// may perfectly well be opened on.
pub const NONE: Rd = Rd::NONE;

declare! {
    /// `/self/dev/input/keyboard`: what was typed, a stream.
    ///
    /// A write of the cell is key codes, eight bytes little endian
    /// each, so a line typed from another Client is one op; a read
    /// gives one `Press` and takes it for that handle alone.
    /// `when` and `source` are the Client's and not the writer's, as
    /// `/sys/log`'s `time` and `mark` are the Kernel's: `when` is the
    /// clock the Host was made with, and `source` the rd of whoever
    /// put the key there. Neither is a cursor; they are there from the
    /// first key so a stream recorded today merges and replays later.
    api keyboard ver 1 {}
    record Press { key: u64, when: u64, source: Rd }
}

declare! {
    use crate::keyboard::Press;
    /// Explicit consumption on a keyboard READ handle.
    ///
    /// `take` advances the read cursor and leaves the Press unacknowledged.
    /// `acknowledge` consumes that many taken Presses in FIFO order, refusing
    /// a count beyond the outstanding prefix before advancing any cursor.
    /// Only the active region's primary handle determines input handover.
    /// Independent observers do not move that boundary. Byte Read consumes
    /// immediately and is Busy while this handle has outstanding takes.
    /// A stalled reader inherits the keyboard's existing bounded retention;
    /// after a retention gap, outstanding takes must be acknowledged first.
    api keyboard_consumer ver 1 {
        0 take() -> Press: READ;
        1 acknowledge(count: u64) -> (): READ;
    }
}

declare! {
    /// `/self/dev/windows/0`: one region of a Client's display.
    ///
    /// `size` is how big it is, in the cells of whatever draws it;
    /// `view` is what the Plugin holding the region answers. A `View`
    /// names the rd it is in the bytes of and is otherwise in those
    /// bytes: the first byte shown, where the cursor is and what shape
    /// it takes, styled spans, and the Plugin's own word for its
    /// region. How that becomes a picture is the Client's, which reads
    /// `over` for the text to lay the View out on.
    /// A style span paints its text and the gap a wrap leaves. Only
    /// SELECTION and MATCH also paint the covered line-end cell.
    ///
    /// A script may `paint` a temporary text overlay without changing
    /// the Buffer or its Plugin. Text is clipped to the window's cells;
    /// `clear` restores the Plugin's view. Opening another resource
    /// clears the overlay too. Input still reaches the original Plugin.
    ///
    /// ```ignore
    /// use client.window
    /// window.paint (window.at "/self/dev/windows/0") "hello"
    /// ```
    /// `layout` binds one READ rows provider during Client assembly.
    /// Only composition may invoke it; Plugins are Denied. A second
    /// binding is Busy; NONE and undeclared providers are Invalid.
    api window ver 2 {
        0 paint(text: utf8(65536)) -> (): WRITE;
        1 clear() -> (): WRITE;
        2 layout(provider: Rd) -> (): WRITE;
    }
    record Size { cols: u64, rows: u64 }
    record View { over: Rd, top: u64, cursor: u64, shape: u64,
                  spans: [Span; 4096], status: utf8(4096) }
    record Span { from: u64, to: u64, style: u64 }
}

declare! {
    /// `/self/dev/display`: what the Client shows, a Container of
    /// however many forms the tree under it holds — `0` today.
    ///
    /// `display/0/info` is what THIS one is, a file a fact, as
    /// `/sys/info` is what the Kernel is: `rows` and `cols`, decimal
    /// text the drawer wrote, are the whole terminal (not the
    /// region's own `windows/0/size`, which excludes chrome rows), and
    /// a missing file is a fact this display has
    /// not — a gui would add `pixels`, `ppi`, a length, none of it
    /// moving what is here.
    ///
    /// `display/0/text` is what it shows: the frame the drawer laid
    /// out. `lines` are its rows top to bottom, a tab already its
    /// spaces and the rows below the last not sent; `status` stays
    /// apart, as it does in a [`window::View`]. When Lines fill every
    /// row, they occupy the whole screen with no separate status row.
    /// A one-row screen with no Lines may show status alone.
    /// `row` and `col` are
    /// the cursor: the line, and the BYTE in that line's `text` —
    /// what a column is belongs to the reader, a tui counting cells
    /// and a gui glyphs. `rows` is carried again here, the height
    /// this frame was drawn for, so one read of `text` alone says
    /// what it was drawn for and a resize cannot land between two
    /// reads of it.
    ///
    /// A `Run` is in the bytes of its `Line`'s `text`, as a `View`'s
    /// `Span` is in the bytes of `over`, `to` one past `text`'s own
    /// length where the run runs on into the newline `text` does not
    /// carry. `style` is a look ([`reovim_sdk::look`]), the drawer's
    /// theme having resolved it already: never 0, and a line's runs
    /// never overlap and stand in order of `from`.
    api display ver 1 {}
    record Screen { rows: u64, row: u64, col: u64, shape: u64,
                    lines: [Line; 1024], status: utf8(4096) }
    record Line { text: utf8(4096), runs: [Run; 1024] }
    record Run { from: u64, to: u64, style: u64 }
}

declare! {
    /// `/self/<plugin>/<n>/looks`: what a Plugin draws over a Buffer.
    ///
    /// `<n>` is the name the draft goes by under `/self/dev/buffers`,
    /// so one Plugin serves one node per Buffer it decorates. The
    /// drawer finds them by this declaration and not by the Plugin's
    /// name: it walks the homes under `/self`, and a node that does not
    /// offer this api is passed over.
    ///
    /// `runs` answers the looks over the bytes `from..to`, which is the
    /// viewport and no more, in whatever order the Plugin found them. A
    /// `Look` is in the bytes of the Buffer, as a [`window::Span`] is:
    /// `style` is a meaning of the theme ([`reovim_sdk::sgr`]) and
    /// never a colour, and `priority` orders the painting, the higher
    /// over the lower and the region's own spans over both. Resolved looks
    /// compose by [field](reovim_sdk::look::over). The Plugin
    /// is called and never ticked: it parses what the range holds when
    /// it is asked. Queries must not advance background execution.
    ///
    /// `Runs.settled` is false while exact current presentation is pending.
    /// Retained runs remain usable; the drawer requests a continuation.
    /// Cold providers may return Busy and request the same continuation.
    ///
    /// `Range.window` is the requesting window identity, not focus;
    /// NONE is unscoped. Providers may scope results to that window.
    /// Every look kind has `until` in the Client Host's monotonic ns:
    /// zero is indefinite; a look is visible only while now < until.
    /// The Client retains queried items and the earliest deadline,
    /// removes expired items locally and redraws without another
    /// Plugin/source read at expiry. Modify, source, geometry and
    /// content-generation changes invalidate retained presentation.
    ///
    /// `lines` answers virtual items anchored at UTF-8 source bytes.
    /// Both query endpoints include anchors; EOF is legal. A newline
    /// belongs to its preceding source line; final EOF uses that line.
    /// Placement is Below=0, Col=1, Eol=2, Above=3 or Overlay=4. Invalid tags,
    /// anchors or controls other than tabs are omitted with a diagnostic.
    /// `style` is a semantic theme meaning. Within one anchor/placement,
    /// priority orders items lower first; ties preserve discovery order.
    ///
    /// Col inserts cells before its anchor. A source cursor on that
    /// byte draws after the inserted cells. Inline cells participate
    /// in wrapping. Eol adds one separator space after the source
    /// line's last cell; its text clips without wrapping. Above and
    /// Below are complete clipped rows, with blank sign/number gutters.
    /// Below preserves its existing wrapped-row anchor semantics.
    /// Source bytes and editing positions never include virtual text.
    /// Inline pointer hits map to their anchor; Eol cells and whole
    /// virtual rows are Invalid, never guessed source positions.
    ///
    /// All placements share the painted source projection with row
    /// motion, cursor geometry, pointer mapping and scrollbar metrics.
    /// Whole rows consume height, scrolloff and page distance but are
    /// not cursor destinations. Motion skips/clamps unaddressable
    /// targets in its direction. Tops address source blocks, not an
    /// offset inside virtual output. A top line's Above rows precede
    /// it as space permits; excess clips from the top. Below output
    /// clips at the bottom. No independent virtual-block scrolling.
    ///
    /// The Plugin node owns rows, with no separate installation or ID.
    /// Omission removes a row next frame; Plugin removal or draft close
    /// removes all its rows. The Plugin recomputes anchors after edits
    /// and owns stale styling, replacement and clearing. Changes must
    /// emit Modify on the node to request redraw. Rows never enter
    /// Buffer text, editing operations or saved bytes.
    ///
    /// Overlay uses a source line-start `at` and zero-based unwrapped
    /// display `column`, including tab expansion. Other placements require
    /// column=0. Overlay paints width-one scalars on blank space/tab cells
    /// only, including blank end padding. It never covers text or changes
    /// wrapping, source geometry or pointer hits. Folds clip it away.
    ///
    /// Version 7 replaces Experimental version 6; callers rebuild.
    /// Providers without display-only rows or signs return Unsupported.
    /// `signs` selects gutter marks for the byte viewport. Sign.line is
    /// the zero-based absolute source line; glyph is one width-one scalar
    /// without controls. Look is a semantic theme meaning. Highest priority
    /// wins per line; equal priority preserves provider discovery order.
    /// Signs render only on the first wrapped row and never change bytes.
    /// Queries only read retained presentation; work runs off drawing.
    ///
    /// ```ignore
    /// use client.looks
    /// window = resource /self/dev/windows/0
    /// looks.lines (looks.at /self/notebook/0/looks) 0 100 window
    /// ```
    api looks ver 7 {
        0 runs(args: Range) -> Runs: READ;
        1 lines(args: Range) -> [Virtual; 4096]: READ;
        2 signs(args: Range) -> [Sign; 4096]: READ;
    }
    record Range { from: u64, to: u64, window: Rd }
    record Runs { items: [Look; 4096], settled: bool }
    record Look { from: u64, to: u64, style: u64, priority: u64,
                  until: u64 }
    record Virtual { at: u64, placement: u8, column: u64, priority: u64,
                     text: utf8(4096), style: u64, until: u64 }
    record Sign { line: u64, glyph: utf8(4), look: u64, priority: u64,
                  until: u64 }
}

impl looks::Virtual {
    /// A complete display-only row below its source anchor's wrapped row.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::looks::Virtual::BELOW, 0);
    /// ```
    pub const BELOW: u8 = 0;
    /// Inline display cells before the source anchor.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::looks::Virtual::COL, 1);
    /// ```
    pub const COL: u8 = 1;
    /// Clipped text after the source line's last cell and one space.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::looks::Virtual::EOL, 2);
    /// ```
    pub const EOL: u8 = 2;
    /// A complete display-only row above its source line.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::looks::Virtual::ABOVE, 3);
    /// ```
    pub const ABOVE: u8 = 3;
    /// Blank-cell decoration without source or pointer geometry changes.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::looks::Virtual::OVERLAY, 4);
    /// ```
    pub const OVERLAY: u8 = 4;
}

declare! {
    /// `/self/dev/open`: the region shows something else.
    ///
    /// A Plugin asks its Client to show `target` here, in the Plugin
    /// `plugin` names or, with an empty name, in the one the Client's
    /// table gives that rd's shape. `name` is the path a region over
    /// nothing was opened with, there being no such file, and `line`
    /// the line to begin at, counted from 1; 0 is none of either.
    ///
    /// `locator` is where in what it opens the region is to land, in
    /// the grammar the Plugin that serves the target owns: text's is
    /// `LINE`, `LINE:COL`, `FROM-TO` and `LINE:COL-LINE:COL`, and
    /// another domain's begins with a letter that names it. Whoever
    /// makes the ask never reads it; an empty one asks for nothing,
    /// and one the Plugin cannot read is that Plugin's to answer.
    ///
    /// The call answers nothing, the asking Plugin being on the stack:
    /// the Client records the ask and acts on it at the next read of
    /// the region's view, which is after the call it is inside has
    /// returned. A Client with no Plugin for the ask leaves the region
    /// as it is and says so in the log.
    ///
    /// `back` is the other way: the region shows again what it showed
    /// before the last `open`, in a Plugin made afresh. A region that
    /// has taken no step yet has nothing to go back to, and the Client
    /// ends there.
    api open ver 1 {
        0 open(ask: Ask) -> (): WRITE;
        1 back() -> (): WRITE;
    }
    record Ask {
        target: Rd, plugin: utf8(64), name: utf8(4096), line: u64,
        locator: utf8(64)
    }
}

declare! {
    /// `/self/dev/buffers`: the Buffers this Client holds, each a
    /// draft over one of the server's.
    ///
    /// `open` takes the rd a `text.open` would take, the caller having
    /// resolved it, and a source a draft is already over answers that
    /// draft, so a region shown twice costs one Buffer. `scratch` is a
    /// draft over nothing, which gains a source at a `save_as`.
    /// `close` takes the draft out of the tree with the handle it held
    /// on its Buffer; what was pending goes with it.
    api buffers ver 1 {
        0 open(source: Rd) -> Rd: WRITE;
        1 scratch() -> Rd: WRITE;
        2 close(draft: Rd) -> (): WRITE;
    }
}

declare! {
    /// `/self/dev/buffers/N`: the draft's own api, beside the `text`,
    /// `history` and `publish` editable Buffers offer. Read-only
    /// presentations retain a READ source handle and have no History.
    /// They reject edits and publication with `Denied`; sync/reload
    /// and content generation remain available.
    ///
    /// A `replace` on a draft joins the pending revision and `sync` is
    /// what makes it a state on the server. A caller that wants a
    /// revision boundary asks for one. Once a flush finds another
    /// Client's run landed first, the draft is stale: `sync`, Undo,
    /// Redo, save and further edits return `Stale` without a wire call,
    /// keeping accepted text until `reload` takes the server's head.
    ///
    /// Capacity flushes are undo boundaries today. `reserve` validates
    /// 1..=256 edits, returning `Invalid` outside that bound and `Stale`
    /// for a stale draft. It flushes the prior pending revision only
    /// when that many edits would not fit. This capacity checkpoint is
    /// no lease; unrelated edits may consume room.
    /// `replace_pending` fences the visible generation before editing.
    /// An edit wholly inside the last pending insertion, including an
    /// append at its end, composes into that insertion before the capacity
    /// check. Other spans use normal pending edit behavior. This keeps a
    /// delayed pair suffix in its insertion's undo step without amending
    /// committed History. Compacted text remains limited to 1 MiB;
    /// exhaustion returns `NoSpace` before changing content. Compacted
    /// spans require UTF-8 boundaries (`Invalid`); a generation mismatch
    /// returns `Stale`.
    /// Deferred writes retain at most 16 frozen batches per draft. While
    /// that queue is full, further edits stay local against one anchor;
    /// `sync` may report `NoSpace` without losing accepted input. Overflow
    /// composes across turns into one undo step when a provider transaction
    /// fits. Large raw changes use consecutive 64 KiB transactions and
    /// report their undo-step count on completion.
    /// `generation` counts atomic visible content changes, including
    /// pending edits, undo, redo and reload. Reads preserve it; sync
    /// preserves it unless canonical content differs from the draft.
    /// It is Buffer-owned and independent of syntax view generations.
    /// Capture it before and after reading source to reject stale text;
    /// fence close/reopen additionally by the resolved draft rd.
    /// `status` reads local acknowledgement state without polling. A completed
    /// split raw batch retains its generation in `notice` and a bounded
    /// `message`; a consumer presents each (handle, notice) once.
    /// `held` means an explicit History command, from any caller, owns
    /// the draft model. Consumers retain input until that command releases it.
    /// `cancel` preserves accepted local bytes: sent work may still commit
    /// and stays uncertain until owner readback reconciles it.
    /// Explicit source refresh and its leased status are owned by
    /// `clients/core/api/refresh.md`; it never flushes pending edits.
    /// Version 5 unifies Experimental refresh, pending composition and
    /// retained acknowledgements/cancellation.
    /// Callers rebuild.
    ///
    /// ```no_run
    /// use reovim_client_api::draft;
    /// use reovim_kernel_interface::{Calls, Error, Handle};
    /// fn append(mut ctx: &dyn Calls, h: Handle, at: u64)
    ///     -> Result<(), Error>
    /// {
    ///     let mut call = draft::Call(&mut ctx, h);
    ///     let generation = call.generation()?;
    ///     call.replace_pending(draft::PendingEdit {
    ///         expected_generation: generation,
    ///         at, len: 0, text: ")".into(),
    ///     })
    /// }
    /// ```
    api draft ver 5 {
        0 sync() -> (): WRITE;
        1 reload() -> (): WRITE;
        2 reserve(edits: u32) -> (): WRITE;
        3 generation() -> u64: READ;
        4 refresh(expected: u64) -> Rd: WRITE;
        5 replace_pending(change: PendingEdit) -> (): WRITE;
        6 status() -> Status: READ;
        7 cancel() -> (): WRITE;
    }
    record Refresh {
        done: bool, error: utf8(16), generation: u64, external: bool
    }
    record PendingEdit {
        expected_generation: u64, at: u64, len: u64, text: utf8(1 << 20)
    }
    record Status {
        pending: bool, uncertain: bool, error: utf8(16),
        notice: u64, message: utf8(96), held: bool
    }
}

declare! {
    use crate::keyboard::Press;
    pub use crate::outcome::Outcome;

    /// The resolver's own records: what a Client hands whatever turns
    /// input into editing decisions, and what it is handed back.
    ///
    /// The `resolve` method turns one input into a declared intention.
    /// The Client applies it and owns the editing state and presentation.
    /// Rust and script resolvers share these exact wire types.
    ///
    /// The records describe input and execution, without copying the
    /// text. [`Input`] is one key on its way in, a [`Press`] kept
    /// whole with an `origin` ([`origin`](crate::origin)) saying
    /// whose it is — the user's, a macro's or a `.`'s — and
    /// `released` saying whether a held prefix that matched nothing
    /// let it go, which is a second fact and not another origin: a
    /// macro's released key is still the macro's. A synthetic key
    /// carries the `Press` of the key that made it, so no clock and
    /// no source is invented and a recorded stream replays. [`Fed`]
    /// is the keys a macro or a `.` replays, which the host pushes
    /// back as `Input`s rather than the resolver feeding itself.
    /// [`Command`] is a line for the Client's command surface, whether
    /// typed or resolved from a binding. The surface owns its word cut
    /// and environment; Vim preserves Ex address and bang text until
    /// its host prepares the line. [`Reply`] answers a wait:
    /// `kind` ([`reply`](crate::reply)) says which answer it is,
    /// `text` what the clipboard held or which operation was refused,
    /// and `error` the `Error` as the Kernel numbers it, read for a
    /// `REFUSED` alone; a continuation no longer waited for is stale
    /// and means nothing. [`State`] is what a frame reads once: the
    /// `mode` ([`mode`](crate::mode)), the `showcmd` a pending count
    /// and operator spell (`3d`), and `waiting` the continuation
    /// still unanswered, 0 for none. The host reads no other field of
    /// a resolver.
    ///
    api resolver ver 1 {
        0 resolve(input: Input) -> Outcome: READ;
    }
    record Input { press: Press, origin: u64, released: bool }
    record Released { keys: [u64; 4096] }
    record Fed { keys: [u64; 4096], repeat: bool }
    record Command { line: utf8(4096) }
    record Reply { continuation: u64, kind: u64, text: utf8(65536),
                   error: u64 }
    record State { mode: u64, showcmd: utf8(64), waiting: u64 }
}

/// Whose a [`resolver::Input`] is, its `origin`. Whether a failed
/// prefix let that key go is `released` beside it, not an origin of
/// its own: a key keeps its maker through the release.
pub mod origin {
    /// A key the user typed, which is every key with a clock and a
    /// source of its own.
    pub const TYPED: u64 = 0;
    /// A key a macro replays, carrying the `Press` of the `@a`.
    pub const FED: u64 = 1;
    /// A key a `.` repeats, carrying the `Press` of the `.`.
    pub const REPEAT: u64 = 2;
}

/// Which answer a [`resolver::Reply`] is, its `kind`.
pub mod reply {
    /// The clipboard's own text, for a put that waits on it.
    pub const PASTED: u64 = 0;
    /// The operation did not happen; `text` names it as the row
    /// would and `error` says what stopped it.
    pub const REFUSED: u64 = 1;
}

/// Which mode a [`resolver::State`] is in, its `mode`.
///
/// A mode is the Client's side of the line and never crosses to the
/// Kernel or to a Module: what a resolver calls its modes it numbers
/// here, so the Client that draws the frame and the `mode` cell under
/// its home read the field without knowing the resolver's own enum.
/// The names are Vim's, which is the resolver reovim ships; a
/// resolver with fewer uses fewer, and one with more adds them here
/// beside its own consumer.
pub mod mode {
    /// Keys are commands: the mode an editor opens in.
    pub const NORMAL: u64 = 0;
    /// Keys are text.
    pub const INSERT: u64 = 1;
    /// A line is being composed for the shell — `:` — which is the
    /// bridge out of the editor and a mode like any other.
    pub const COMMAND: u64 = 2;
    /// A run of characters is selected.
    pub const VISUAL: u64 = 3;
    /// Whole lines are selected.
    pub const VISUAL_LINE: u64 = 4;
    /// A block of columns is selected.
    pub const VISUAL_BLOCK: u64 = 5;
    /// Keys overwrite existing scalars, extending at the line end.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::mode::REPLACE, 6);
    /// ```
    pub const REPLACE: u64 = 6;
    /// Window navigation and layout commands.
    ///
    /// ```
    /// assert_eq!(reovim_client_api::mode::WINDOW, 7);
    /// ```
    pub const WINDOW: u64 = 7;
}

/// The nine a span may mean, the sdk's own theme: [`SELECTION`] and
/// [`MATCH`] are the Plugin's own, and no Driver writes them; the rest
/// stand for the same colors a Driver under `/bin` prints in. A
/// theme resolves each to a look ([`reovim_sdk::look`]) in one place,
/// clients/tui's own layout.
pub use reovim_sdk::sgr::{
    BLUE, BOLD, DIM, GREEN, MATCH, RED, RED_BOLD, SELECTION, YELLOW,
};

/// A look: what a run of text is drawn in, bits and never a theme's
/// name for one — [`display::Run`]'s `style`.
pub use reovim_sdk::look;

/// A cursor drawn over the cell it is on.
pub const BLOCK: u64 = 0;
/// A cursor drawn as a bar before the cell it is on, which is where a
/// char begins however many cells it takes.
pub const BAR: u64 = 1;

/// The cells `c` takes on the screen.
///
/// Two for the East Asian wide and fullwidth chars a terminal draws
/// double (Hangul, the CJK ideographs, kana, the fullwidth forms,
/// emoji), one for the rest. A tab is the caller's, as its width
/// depends on where it stands.
#[must_use]
pub const fn width(c: char) -> usize {
    let wide = matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

/// Whether a mark is a single printable scalar occupying one display cell.
///
/// ```
/// use reovim_client_api::single_cell;
/// assert!(single_cell("↪"));
/// assert!(!single_cell("界"));
/// ```
#[must_use]
pub fn single_cell(mark: &str) -> bool {
    let mut chars = mark.chars();
    chars.next().is_some_and(|c| !c.is_control() && width(c) == 1)
        && chars.next().is_none()
}

/// The cell [`display::Screen`]'s own cursor stands at, in its
/// `row`'s own text: the same width [`width`] counts every char in.
///
/// `row` past `lines` is 0, there being no text to stand in; `col`
/// past its text is its end. A `col` on no char's own boundary — a
/// byte a corrupted or a stale frame named, and not one the drawer
/// ever meant — falls back to the nearest boundary below it and not
/// above: the boundary above may open a wholly different char, and
/// counting into one `col` never pointed at overstates where it
/// stands.
#[must_use]
pub fn column(screen: &display::Screen) -> usize {
    let row = usize::try_from(screen.row).unwrap_or(usize::MAX);
    let Some(line) = screen.lines.get(row) else { return 0 };
    let mut at =
        usize::try_from(screen.col).unwrap_or(usize::MAX).min(line.text.len());
    while !line.text.is_char_boundary(at) {
        at -= 1;
    }
    line.text[..at].chars().map(width).sum()
}

/// Where the named keys start, past the last scalar a char can be.
const NAMED: u64 = 0x11_0000;
/// Where Control and a char start, past the named keys.
const CTRL: u64 = 0x12_0000;
/// Where Alt and a char start, past Control and a char: the first
/// code past `CTRL + 0x10_ffff`. No code a build before this one
/// wrote changes meaning.
const ALT: u64 = 0x23_0000;

/// One key as the terminal gave it, already decoded by the host.
///
/// Raw keys never cross the wire: what does is the code of
/// [`Self::code`], which is what a write of the keyboard carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Char(char),
    Enter,
    /// Shift and Enter, when reported distinctly by the terminal.
    ShiftEnter,
    /// Control and Enter, when reported distinctly by the terminal.
    CtrlEnter,
    Tab,
    Backspace,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// Control and a letter, lower case.
    Ctrl(char),
    Esc,
    /// Alt and a char, as typed: a terminal tells `<M-x>` from
    /// `<M-X>` as it cannot for Control.
    Alt(char),
}

impl Key {
    /// The key as [`keyboard::Press`] carries it.
    ///
    /// A char is its scalar value, a named key stands above every
    /// char, and Control and a char above those.
    #[must_use]
    pub fn code(self) -> u64 {
        match self {
            Self::Char(c) => u64::from(c),
            Self::Enter => NAMED,
            Self::Tab => NAMED + 1,
            Self::Backspace => NAMED + 2,
            Self::Left => NAMED + 3,
            Self::Right => NAMED + 4,
            Self::Up => NAMED + 5,
            Self::Down => NAMED + 6,
            Self::Home => NAMED + 7,
            Self::End => NAMED + 8,
            Self::Esc => NAMED + 9,
            Self::ShiftEnter => NAMED + 10,
            Self::CtrlEnter => NAMED + 11,
            Self::Ctrl(c) => CTRL + u64::from(c),
            Self::Alt(c) => ALT + u64::from(c),
        }
    }

    /// The key `code` stands for, or nothing for a code that is none.
    #[must_use]
    pub fn of(code: u64) -> Option<Self> {
        let scalar = |base: u64| {
            u32::try_from(code - base).ok().and_then(char::from_u32)
        };
        if code >= ALT {
            return scalar(ALT).map(Self::Alt);
        }
        if code >= CTRL {
            return scalar(CTRL).map(Self::Ctrl);
        }
        if code < NAMED {
            return scalar(0).map(Self::Char);
        }
        Some(match code - NAMED {
            0 => Self::Enter,
            1 => Self::Tab,
            2 => Self::Backspace,
            3 => Self::Left,
            4 => Self::Right,
            5 => Self::Up,
            6 => Self::Down,
            7 => Self::Home,
            8 => Self::End,
            9 => Self::Esc,
            10 => Self::ShiftEnter,
            11 => Self::CtrlEnter,
            _ => return None,
        })
    }
}

/// Up to `len` bytes of `bytes` from `at`, which is how a Plugin's own
/// cell answers a read; the Kernel's, so it is one and not two.
pub use reovim_kernel_interface::part;

declare! {
    use crate::RuntimeDiagnostic;

    /// Execute Fipe at this Client's `/self/fipe/exec`.
    /// Each call returns its own output cell; closing retires it.
    /// `load`, `source`, and `line` return encoded `LineResult` cells.
    /// `metadata` returns declarations for help and completion.
    /// `line` contains an encoded `LineResult`: presented output bytes,
    /// diagnostics, and a Fault's display text (empty when
    /// absent). Tier is 0 for success, 1 for a shown Result.Err, and
    /// 2 for a refused line or Fault. A surface runs one line at a time;
    /// nested `line` calls to that surface return `Busy`. Commands return
    /// further work for their host to run after the current call returns.
    /// Evaluation Show casts are plain data (screen 0, no color); final
    /// presentation uses the surface screen/color via Show.presentation.
    /// A nonempty Line.label names a whole unit in diagnostics. An empty
    /// label uses the surface name. LineResult.values locates each nonempty
    /// top-level presentation in the submitted text; tier is 0 for Ok or
    /// an ordinary value, 1 for Err. The aggregate output is unchanged.
    /// Located values share the one-MiB output budget and have at most
    /// 4096 entries; each entry holds at most one MiB of output.
    /// Surface home paths isolate bindings;
    /// they do not grant authority beyond the caller's host grants.
    /// A load/source requested during a running line is queued on that
    /// surface, accepted with tier 0, and executed in order after the
    /// line on the same Session. Its output/diagnostics join the line's;
    /// the final tier is the worst. Nested line calls remain Busy.
    /// File continuations are bounded to 64 queued/executed requests
    /// and 8 MiB of pending source text per active surface.
    /// Final Ok/Err present their payload, and unit presents nothing.
    /// Surfaces send tier-1 output to their error stream; other output
    /// goes to their normal sink. Fault and diagnostic text are separate.
    /// A Client draft at `/self/dev/buffers/N` is its own surface;
    /// callers share its session only within that Client's grants.
    /// Closing the draft invalidates the surface. Session state is reaped
    /// by resolved rd identity on the next service call.
    /// `restart` drops session names, exports and queued work, preserving
    /// environment and Buffer bytes; synchronous calls return `Busy`,
    /// cooperative work is interrupted.
    /// Replies from the previous Session return `Stale`, including reads
    /// through a handle opened before restart. Close retires the reply.
    /// `spans` carries submitted-text diagnostic byte ranges, half-open,
    /// with severity 2 for errors. Imported-file diagnostics have no
    /// submitted-text span and remain in `diagnostics` only. Diagnostic
    /// text is clipped to 4096 UTF-8 bytes; rendered diagnostics remain
    /// unchanged. Queued-file diagnostics never borrow the caller's
    /// source coordinates. `runtime` carries at most one Error diagnostic
    /// from the submitted namespace, with submission-local UTF-8 byte spans
    /// and producer `fipe.run`. Foreign Faults remain in `fault` only.
    /// `start` returns a retained client.execution with LineResult payload.
    /// Version 5 replaces Experimental version 4; callers rebuild.
    api exec ver 5 {
        0 load(input: File) -> Rd: WRITE;
        1 source(input: File) -> Rd: WRITE;
        2 line(input: Line) -> Rd: WRITE;
        3 metadata(surface: utf8(256)) -> Rd: WRITE;
        4 restart(surface: utf8(256)) -> (): WRITE;
        5 start(input: Line) -> Rd: WRITE;
    }
    record Metadata { commands: [Command; 4096] }
    record Command {
        name: utf8(256), doc: utf8(4096), form: utf8(4096),
        flags: [utf8(256); 256]
    }
    record File { surface: utf8(256), path: utf8(4096) }
    record Line {
        surface: utf8(256), label: utf8(4096), text: utf8(1_048_576)
    }
    record Located { line: u64, tier: u8, output: [u8; 1_048_576] }
    record Diagnostic {
        from: u64, to: u64, severity: u8, text: utf8(4096)
    }
    record LineResult {
        runtime: [RuntimeDiagnostic; 1],
        spans: [Diagnostic; 4096],
        values: [Located; 4096],
        output: [u8; 1_048_576],
        diagnostics: utf8(1_048_576),
        fault: utf8(65_536),
        tier: u8,
        stream: Rd
    }
}

declare! {
    /// Retained execution observed independently of its observer handles.
    /// State never advances work. Result is Busy before completion and
    /// returns an owner's encoded payload cell when terminal. Interrupt
    /// stops a cooperative run without undoing completed host effects.
    /// Phases are queued, preparing, running, done, interrupted, stale,
    /// failed. Steps counts actual VM stops. NONE is never a run handle.
    /// Reset fences old observations and payload reads as Stale.
    ///
    /// ```ignore
    /// use client.execution
    /// execution.state (execution.at /self/notebook/0/execution)
    /// ```
    api execution ver 1 {
        0 state() -> State: READ;
        1 result() -> Rd: READ;
        2 interrupt() -> (): WRITE;
    }
    record State { phase: utf8(11), steps: u64 }
}

declare! {
    use crate::exec::LineResult;

    /// `/self/notebook/N`: cell runs over `/self/dev/buffers/N`.
    /// The Plugin reads through public Buffer operations and uses that
    /// draft's exec surface. No execution or output changes Buffer text.
    /// See `plugins/notebook/README.md` for ranges and lifecycle.
    /// `run`, `run_at` and `result` return close-to-retire cells encoding
    /// `Run`; `cells` returns one encoding `Cells`, ordered by cell index.
    /// Summaries cover only executed cells; re-running replaces a record.
    /// `result` refuses an unrun cell with `Invalid`. A changed snapshot
    /// returns `Stale`; generation is the Buffer-owned content generation.
    /// Restart clears stored runs and restarts the draft's exec surface.
    /// Replies retain their Session epoch: reads after restart are `Stale`,
    /// including handles already open; close still retires those replies.
    /// `run_next(byte)` returns an encoded `Next`: the completed run and
    /// the next cell's first byte, or `byte` itself at the last cell.
    /// `run_all()` returns encoded `Cells` for this invocation, in source
    /// order, stopping after and including the first nonzero result tier.
    /// `start*` returns retained client.execution observations with the
    /// corresponding Run, Next or Cells payload. Polls never advance a VM.
    /// Version 4 replaces Experimental version 3; callers rebuild.
    ///
    /// ```ignore
    /// use client.notebook
    /// notebook.cells (notebook.at /self/notebook/0)
    /// ```
    api notebook ver 4 {
        0 run(cell: u64) -> Rd: WRITE;
        1 run_at(byte: u64) -> Rd: WRITE;
        2 cells() -> Rd: READ;
        3 result(cell: u64) -> Rd: READ;
        4 restart() -> (): WRITE;
        5 run_next(byte: u64) -> Rd: WRITE;
        6 run_all() -> Rd: WRITE;
        7 start(cell: u64) -> Rd: WRITE;
        8 start_at(byte: u64) -> Rd: WRITE;
        9 start_next(byte: u64) -> Rd: WRITE;
        10 start_all() -> Rd: WRITE;
    }
    record Run {
        cell: u64, from: u64, to: u64, generation: u64,
        result: LineResult
    }
    record Next { run: Run, at: u64 }
    record Ran {
        cell: u64, from: u64, to: u64, generation: u64, tier: u8
    }
    record Cells { runs: [Ran; 4096] }
}

#[cfg(test)]
mod tests {
    use alloc::string::{String, ToString};
    use alloc::vec;

    use super::notation::keys;
    use super::{Key, column, display};

    /// Every key there is, in the order `Key` declares them.
    fn every() -> alloc::vec::Vec<Key> {
        let named = [
            Key::Enter,
            Key::ShiftEnter,
            Key::CtrlEnter,
            Key::Tab,
            Key::Backspace,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::Esc,
        ];
        let chars = ['a', '0', ' ', 'é', '한', '\u{10ffff}'];
        let mut keys: alloc::vec::Vec<Key> = named.into();
        keys.extend(chars.map(Key::Char));
        keys.extend(chars.map(Key::Ctrl));
        keys.extend(chars.map(Key::Alt));
        keys
    }

    #[test]
    fn a_key_is_its_code_and_back() {
        for key in every() {
            assert_eq!(Key::of(key.code()), Some(key), "{key:?}");
        }
        assert_eq!(Key::of(u64::from('x')), Some(Key::Char('x')));
        assert_eq!(Key::of(0x11_000c), None, "no such named key");
        assert_eq!(Key::of(0xd800), None, "not a char");
        assert_eq!(Key::of(u64::MAX), None, "not a char either");
    }

    #[test]
    fn notation_names_the_keys_vim_names() {
        let parsed =
            keys("a<Esc>:wq<CR><C-r><BS><lt>é<M-x><M-X><Space>").unwrap();
        let expected = [
            Key::Char('a'),
            Key::Esc,
            Key::Char(':'),
            Key::Char('w'),
            Key::Char('q'),
            Key::Enter,
            Key::Ctrl('r'),
            Key::Backspace,
            Key::Char('<'),
            Key::Char('é'),
            Key::Alt('x'),
            Key::Alt('X'),
            Key::Char(' '),
        ];
        assert_eq!(parsed, expected);
        assert_eq!(keys("<Nope>"), None);
        assert_eq!(keys("<C-"), None);
        assert_eq!(keys("<M->"), None);
        assert_eq!(keys("<M-xy>"), None);
        assert_eq!(keys("<A-x>"), None);
    }

    #[test]
    fn modified_enter_has_distinct_notation_and_stable_wire_codes() {
        assert_eq!(
            keys("<CR><S-CR><C-CR><S-Enter><C-Enter>"),
            Some(vec![
                Key::Enter,
                Key::ShiftEnter,
                Key::CtrlEnter,
                Key::ShiftEnter,
                Key::CtrlEnter,
            ]),
        );
        assert_eq!(Key::ShiftEnter.code(), 0x11_000a);
        assert_eq!(Key::CtrlEnter.code(), 0x11_000b);
    }

    /// A `col` inside a multi-byte char (a byte no drawer ever named,
    /// a stale or a corrupted frame's own) does not panic on the
    /// slice, and falls back to that char's own start: `'한'` is bytes
    /// 1..4 of "a한b", so byte 2 (inside it) counts no further than
    /// `'a'` alone.
    #[test]
    fn column_inside_a_multibyte_char_does_not_panic() {
        let line = display::Line { text: "a한b".to_string(), runs: vec![] };
        let screen = display::Screen {
            rows: 1,
            row: 0,
            col: 2,
            shape: 0,
            lines: vec![line],
            status: String::new(),
        };
        assert_eq!(column(&screen), 1);
    }
}

declare! {
    /// Optional Client insert pairing policy at `/self/pairs/resolve`.
    /// `before` handles known owned step-over without reading syntax.
    /// After applying the scalar, `accepted` records its actual UTF-8
    /// insertion or step-over and returns whether exact work is pending.
    /// Neither operation waits for a tree. `active: false` bypasses pair
    /// edits and capacity policy, preserving ordinary insertion behavior.
    ///
    /// Composition calls `poll` only with no input ready. It advances
    /// bounded exact work and returns `Busy` until one decision is ready.
    /// Queued scalars always dispatch; a non-scalar clears pending work
    /// before normal handling. No call syncs History. `clear` also retires
    /// ownership on movement, reload, disable or cancellation.
    ///
    /// Keys and decisions fence the draft's visible content generation,
    /// independently of syntax view generations. A handled decision
    /// optionally replaces one UTF-8 byte span and sets the insertion
    /// cursor. A polled decision preserves the latest accepted cursor.
    /// The host validates generation, spans and cursor before
    /// applying it through draft `replace_pending`. Foreign edits,
    /// including same-byte writes, invalidate pending provenance.
    /// Version 2 replaces Experimental version 1; callers rebuild.
    ///
    /// ```ignore
    /// pairs.clear (pairs.at "/self/pairs/resolve") draft
    /// ```
    api pairs ver 2 {
        0 before(key: PairKey) -> PairDecision: READ;
        1 accepted(key: PairKey) -> bool: READ;
        2 clear(draft: Rd) -> (): READ;
        3 poll(draft: Rd) -> PairDecision: READ;
    }
    record PairKey {
        draft: Rd, generation: u64, at: u64, cursor: u64, scalar: u64
    }
    record PairDecision {
        generation: u64, active: bool, handled: bool, edit: bool,
        at: u64, len: u64, text: utf8(65536), cursor: u64
    }
}
declare! {
    /// `/self/vim/saving`: the current save batch, independent of message
    /// text. Raw READ and `state` return the same record and advance no job.
    /// `phase` is exactly idle, running, done or failed. The first accepted
    /// save attempt increments `sequence`; write-all/global continuation
    /// jobs keep it. A queued save starts a new sequence after that batch.
    /// Sequence overflow refuses a new batch with NoSpace before starting
    /// work. Modify announces every change. The cell retires with its Vim
    /// stay; sequence never wraps while the Editor instance lives.
    /// Idle has no running batch. Done means all its jobs completed
    /// durably. Failed means at least one candidate failed. `error` is empty
    /// outside failed, otherwise failure text limited to 4096 UTF-8 bytes.
    /// A failed save is a completed batch, not a helper timeout. Quit may
    /// still refuse newer modified text after the saved snapshot succeeds.
    ///
    /// ```ignore
    /// use client.saving
    /// saving.state (saving.at /self/vim/saving)
    /// ```
    api saving ver 1 {
        0 state() -> State: READ;
    }
    record State { sequence: u64, phase: utf8(7), error: utf8(4096) }
}

impl Default for saving::State {
    fn default() -> Self {
        Self {
            sequence: 0,
            phase: "idle".into(),
            error: alloc::string::String::new(),
        }
    }
}

declare! {
    /// `/self/diagnostics/N`: analysis of `/self/dev/buffers/N`.
    ///
    /// Read returns UTF-8 compiler lines; `snapshot` returns their typed
    /// source. Both use one installed Snapshot and never run analysis.
    /// `version` is the Buffer-owned content generation, advanced on
    /// every content change, including unsaved edits, undo and reload.
    /// It is neither a History revision nor a file modification time.
    /// Results are fenced by resolved draft identity and generation.
    /// Pending or invalidated results return Busy; draft close is Gone.
    ///
    /// `source` identifies the producer, e.g. "fipe" or "rust-analyzer".
    /// `from..to` is a half-open UTF-8 byte span in this Buffer version;
    /// an empty span anchors a point, including EOF. Severity follows
    /// LSP: 1 error, 2 warning, 3 information, 4 hint.
    /// `code` is a sequence of at most one string: [] means absent,
    /// ["E1"] means present. No empty-string sentinel is used.
    /// `related` locates supporting messages in other sources; its
    /// `source` is a source locator, not the producer label.
    /// A successful empty records sequence means checked and clean.
    /// See `diagnostics.md` for bounds, lifecycle and text grammar.
    ///
    /// ```ignore
    /// use client.diagnostics
    /// diagnostics.snapshot (diagnostics.at /self/diagnostics/0)
    /// ```
    api diagnostics ver 1 {
        0 snapshot() -> Snapshot: READ;
    }
    record Snapshot { version: u64, records: [Diagnostic; 64] }
    record Diagnostic {
        source: utf8(256), from: u64, to: u64,
        code: [utf8(256); 1], severity: u8, message: utf8(4096),
        related: [Related; 8]
    }
    record Related {
        source: utf8(256), from: u64, to: u64, message: utf8(1024)
    }
}

declare! {
    /// `/self/dev/jobs`: start owned work on a composition's producer.
    /// Only input bytes and output bytes cross the worker boundary.
    /// A Client without a backend returns Unsupported. Each returned
    /// job offers client.job; closing it never waits or cancels work.
    /// At most 64 observed jobs are retained per Client.
    ///
    /// ```ignore
    /// use client.jobs
    /// jobs.start (jobs.at /self/dev/jobs) -producer "fipe" -input []
    /// ```
    api jobs ver 1 {
        0 start(request: Request) -> Rd: WRITE;
    }
    record Request { producer: utf8(64), input: [u8; 32 * 1024 * 1024] }
}

declare! {
    /// A job with nonblocking completion. Poll may pump bounded transport
    /// for its producer without waiting. Pending has done=false; completion
    /// has done=true, and either output or an error named by the Kernel's
    /// Error vocabulary. Repeated polls retain the outcome. Output is
    /// bounded to one MiB; an oversized result is Invalid.
    ///
    /// ```ignore
    /// use client.job
    /// # h is the rd returned by jobs.start.
    /// # job.poll h
    /// ```
    api job ver 1 {
        0 poll() -> Status: READ;
    }
    record Status { done: bool, error: utf8(16), output: [u8; 1 << 20] }
}

declare! {
    use crate::diagnostics::Diagnostic;

    /// Owned analysis messages passed through client.jobs.
    /// A producer consumes Input bytes and returns Output bytes. It
    /// cannot read a live Client. `needed` requests absolute resource
    /// paths for the next bounded round; no result is installed until
    /// needed is empty. `error` refuses the current check.
    /// `options` is the producer's explicit configuration; previous
    /// configuration/files are its last accepted declaration batch.
    /// `accepted` permits replacing that batch after a successful check.
    ///
    /// ```ignore
    /// use client.analysis
    /// # Input and Output encode the worker's owned values.
    /// ```
    api analysis ver 1 {}
    record File {
        path: utf8(4096), source: Rd, version: u64,
        text: utf8(8 * 1024 * 1024)
    }
    record Input {
        path: utf8(4096), text: utf8(8 * 1024 * 1024),
        options: utf8(65536), files: [File; 64],
        previous: utf8(65536), previous_files: [File; 64]
    }
    record Output {
        records: [Diagnostic; 64], needed: [utf8(4096); 64],
        used: [utf8(4096); 64], accepted: bool, error: utf8(4096)
    }
}

declare! {
    /// `/self/dev/clipboard`: explicit jobs over the local clipboard.
    /// Retain the returned READ handle and poll client.job; closing
    /// cancels unfinished clipboard work. Legacy writes queue work,
    /// while legacy reads return Busy until fresh bytes are available.
    ///
    /// ```ignore
    /// use client.clipboard
    /// clipboard.start_write (clipboard.at "/self/dev/clipboard") -text "copy"
    /// ```
    api clipboard ver 1 {
        0 start_read() -> Rd: READ;
        1 start_write(text: utf8(1 << 20)) -> Rd: WRITE;
    }
}

declare! {
    /// `/self/git/N`: committed-revision Git presentation.
    /// Opening a file's node with WRITE can evict a hidden file's signs to
    /// take its slot. If all slots are held by shown or busy files, the open
    /// returns NoSpace. Files outside the filesystem root return Unsupported.
    /// Git provider refusals, including Unsupported, propagate to the caller.
    /// Navigation never advances analysis. Pending queries return Busy;
    /// empty completed snapshots return Invalid. Lines are zero-based.
    /// Actions refuse Stale for pending draft edits or moved snapshots.
    /// Stage/reset admit asynchronous work; Plugin messages report results.
    /// Preview queues bounded reads and reports on the message surface.
    api git ver 1 {
        0 navigate(request: Move) -> Destination: READ;
        1 stage(request: Selected) -> (): WRITE;
        2 reset(request: Selected) -> (): WRITE;
        3 preview(request: Selected) -> (): WRITE;
        4 blame(request: Selected) -> (): WRITE;
        5 branches() -> (): WRITE;
        6 log() -> (): WRITE;
    }
    record Move { revision: u64, line: u64, count: u64, backward: bool }
    record Destination { line: u64, message: utf8(128) }
    record Selected { revision: u64, line: u64 }
}

declare! {
    /// A file draft checks the source version used for guarded writes.
    /// Explicit discard returns a draft.Refresh job fenced by generation.
    /// Overwrite stages a stale file for a forced save, returning false
    /// when the draft needs no recovery. With fix_eol, a missing final
    /// LF joins the replacement of nonempty text. can_overwrite checks
    /// both draft and shared text without staging a replacement.
    /// finish_line appends a write's missing LF at the given end offset.
    /// A refused flush retires that change if it was the only one.
    ///
    /// ```
    /// use reovim_client_api::outside;
    /// assert_eq!(outside::decl().method(0).unwrap().name, "changed");
    /// ```
    api outside ver 3 {
        0 changed() -> bool: READ;
        1 discard(expected: u64) -> Rd: WRITE;
        2 abandon() -> (): WRITE;
        3 abandon_view(mount: Mount) -> (): WRITE;
        4 overwrite(fix_eol: bool) -> bool: WRITE;
        5 can_overwrite() -> bool: READ;
        6 finish_line(at: u64) -> (): WRITE;
    }
    record Mount { buffer: Rd, source: Rd, view: Rd, draft: Rd }
}
