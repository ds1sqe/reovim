//! Experimental Client window-manager and composition contracts.
//!
//! Ownership, validation and lifecycle live in `../windows.md`.
//! Existing window, region and rows declarations remain unchanged.
//!
//! ```
//! use reovim_client_api::{NONE, windows::windows::Current};
//! let current = Current { revision: 0, tab: NONE, window: NONE };
//! assert_eq!(current.window, NONE);
//! ```

use reovim_sdk::declare;

/// Display option for fitting the focused tile.
///
/// ```
/// assert_eq!(reovim_client_api::windows::AUTORESIZE, "autoresize");
/// ```
pub const AUTORESIZE: &str = "autoresize";

/// Why a file did not open: the text Module has no room for it.
///
/// ```
/// assert!(reovim_client_api::windows::FULL.starts_with("too much text"));
/// ```
pub const FULL: &str = "too much text is open: :wa or close a window first";

/// Display option for limiting colour and sign columns to the focused tile.
///
/// ```
/// assert_eq!(reovim_client_api::windows::FOCUSCOLUMNS, "focuscolumns");
/// ```
pub const FOCUSCOLUMNS: &str = "focuscolumns";

/// Display option for temporarily widening a tile after input rests.
///
/// ```
/// assert_eq!(reovim_client_api::windows::AUTOZOOM, "autozoom");
/// ```
pub const AUTOZOOM: &str = "autozoom";

/// Display option for what happens when another Client changed the text:
/// `ask`, `follow` or `keep`.
///
/// ```
/// assert_eq!(reovim_client_api::windows::UPSTREAM, "upstream");
/// ```
pub const UPSTREAM: &str = "upstream";

/// Counter of successful explicit sizing commands under display/0/info.
///
/// ```
/// assert_eq!(reovim_client_api::windows::MANUAL_SIZE, "manualsize");
/// ```
pub const MANUAL_SIZE: &str = "manualsize";

declare! {
    use crate::open::Ask;
    /// `/self/dev/windows`: Client-owned window identities and intent.
    ///
    /// Window/tab/tree identities are Rds, never indices. Splits reuse a
    /// Buffer; they do not clone its text or History. Axis 1 is columns,
    /// 2 rows; before places the new window before its sibling. NONE in
    /// Split.ask.target inherits the source window's Buffer and Plugin.
    /// Show replaces a window's binding with the open Ask. A placed
    /// tool directs the Ask to its file origin. Destination reads that window
    /// before a Plugin authorizes a change.
    /// Focus direction is empty for the named window, or left/right/up/
    /// down/next/previous/first/last/recent. NONE means current. Recent
    /// selects the tab's last accessed window; previous is tree traversal.
    /// Swap exchanges tile positions with a directional neighbour. At an
    /// edge it leaves the layout unchanged. A swap involving a placed
    /// tool returns Denied. Focus keeps its window.
    /// Fit with axis and size zero maximizes both dimensions.
    /// Resize changes allocated cells, not Buffer state; equalize and
    /// zoom are layout intents. Zoom toggles and preserves the split tree.
    /// Float.anchor NONE anchors to the tab's editing area; otherwise it
    /// is a same-tab window. At 0 is its region, 1 its semantic cursor.
    /// Corner 0/1/2/3 is NW/NE/SW/SE.
    /// Float offsets/sizes are requested cells, never screen coordinates.
    /// Separate focusable/mouse flags control keyboard and pointer entry.
    /// Attachment-owned picker/whichkey floats reject tile and focusable=true;
    /// their temporary keyboard focus stays on regions v3.
    /// Current, inspect and node are coherent individually; compare their
    /// revision fields and retry on a changed layout. Attachment names the
    /// registered window Core is preparing during attachment, or the focused
    /// window otherwise; current always retains actual layout/focus facts.
    /// Placement returns revision and Float intent; tiled windows are Invalid.
    /// Screen clipping belongs to TUI; geometry uses the editing area.
    /// Share changes one live split in the current tab, never descendants.
    /// Revision must match current(); require 0 < share < total. TUI owns
    /// cell/minimum calculations and supplies its current content-cell total.
    /// Place opens an ordinary window outside the file tree. Ask.name
    /// is its title; place is side, bottom or float. Content_lines is
    /// the number of source lines. TUI chooses geometry at each size.
    /// Retain permits reuse of an unfocused tool presentation until its
    /// owner signals a change; see places.md and windows.md.
    /// Facts reads committed Client View and pre-decoration source geometry
    /// without executing its Plugin. Generation is draft content generation,
    /// not History head. Cursor, top and segment endpoints are source bytes;
    /// line is zero-based. Segments are a pre-decoration source superset: folds
    /// apply first, collected HIDDEN conceal next, Virtual rows/cells last.
    /// Only conceal needs a refreshed source snapshot before Virtual reads.
    /// Above/Below/Col may push source rows out of the eventual frame. Whole
    /// logical lines are ordered, disjoint and bounded at 64; this is not
    /// pointer-hit geometry. A missing snapshot returns Busy; changed text,
    /// options, View or folds are Stale. Too many visible segments is NoSpace,
    /// never a truncated final answer.
    /// Refresh updates a tool title and content line count in its existing
    /// window. Origin is a same-tab file tile or NONE to retain its current
    /// destination. For a file tile only its Ask name changes.
    /// Layout reads neighbours and possible changes of the focused tile
    /// at the current geometry. An edge returns the same window. Grow
    /// and equalize mean the operation would change split weights.
    api windows ver 7 {
        0 split(request: Split) -> Rd: WRITE;
        1 show(request: Show) -> (): WRITE;
        2 close(window: Rd) -> (): WRITE;
        3 focus(request: Focus) -> Rd: WRITE;
        4 resize(request: Resize) -> (): WRITE;
        5 equalize(tab: Rd) -> (): WRITE;
        6 zoom(window: Rd) -> (): WRITE;
        7 floating(request: Float) -> (): WRITE;
        8 tile(window: Rd) -> (): WRITE;
        9 current() -> Current: READ;
        10 inspect(window: Rd) -> Window: READ;
        11 node(node: Rd) -> Node: READ;
        12 fit(request: Fit) -> (): WRITE;
        13 only(window: Rd) -> (): WRITE;
        14 geometry(provider: Rd) -> (): WRITE;
        15 attachment() -> Rd: READ;
        16 placement(window: Rd) -> Placement: READ;
        17 share(request: Share) -> (): WRITE;
        18 facts(window: Rd) -> Facts: READ;
        19 swap(request: Focus) -> (): WRITE;
        20 place(request: Place) -> Rd: WRITE;
        21 destination(window: Rd) -> Rd: READ;
        22 refresh(request: Refresh) -> (): WRITE;
        23 layout() -> Layout: READ;
    }
    record Layout {
        left: Rd, down: Rd, up: Rd, right: Rd,
        columns: bool, rows: bool, grow: bool, equalize: bool
    }
    record Facts {
        over: Rd, generation: u64, cursor: u64, line: u64,
        focused: bool, indentguides: bool,
        tabstop: u64, shiftwidth: u64, top: u64,
        segments: [Segment; 64]
    }
    record Segment { from: u64, to: u64, line: u64 }
    record Split { window: Rd, ask: Ask, axis: u8, before: bool, size: u64 }
    record Place {
        origin: Rd, ask: Ask, place: utf8(6), content_lines: u64, retain: bool
    }
    record Refresh {
        window: Rd, origin: Rd, title: utf8(4096), content_lines: u64
    }
    record Show { window: Rd, ask: Ask }
    record Focus { window: Rd, direction: utf8(8) }
    record Resize { window: Rd, cols: i64, rows: i64 }
    record Share { revision: u64, node: Rd, share: u64, total: u64 }
    record Fit { window: Rd, axis: u8, size: u64 }
    record Float {
        window: Rd, anchor: Rd, at: u8, corner: u8,
        row: i64, col: i64, width: u64, height: u64,
        z: u64, focusable: bool, mouse: bool
    }
    record Placement { revision: u64, request: Float }
    record Current { revision: u64, tab: Rd, window: Rd }
    record Window {
        revision: u64, tab: Rd, over: Rd, view: Rd, context: Rd,
        layout: Rd, kind: u8, floating: bool,
        place: utf8(6), title: utf8(4096), content_lines: u64, retain: bool
    }
    record Node {
        revision: u64, axis: u8, window: Rd,
        first: Rd, second: Rd, share: u64, total: u64
    }
}

declare! {
    use crate::open::Ask;
    /// `/self/dev/tabs`: ordered tab Resources, each with its own layout.
    ///
    /// Children enumerate stable tab Rds in tabline order. Create appends
    /// and selects a tab with one window over Ask, returning its tab rd.
    /// Select restores that tab's focused window; close releases its
    /// windows without closing shared Buffers. The final tab is Busy.
    /// Move uses a zero-based final index clamped to the last position.
    /// Only retains the named tab, preflighting every other context first.
    /// Snapshots share windows.current's revision; root names a tree node.
    /// Zoomed is NONE when the normal tree is visible. Floats are window
    /// Resources in that tab, discoverable under dev/windows, outside root.
    api tabs ver 1 {
        0 create(ask: Ask) -> Rd: WRITE;
        1 select(tab: Rd) -> (): WRITE;
        2 close(tab: Rd) -> (): WRITE;
        3 inspect(tab: Rd) -> Tab: READ;
        4 r#move(request: Move) -> (): WRITE;
        5 only(tab: Rd) -> (): WRITE;
    }
    record Move { tab: Rd, index: u64 }
    record Tab { revision: u64, root: Rd, focused: Rd, zoomed: Rd }
}

declare! {
    /// `/self/dev/input/pointer`: ordered Client-stamped event stream.
    ///
    /// Each read returns whole Event records from that handle's cursor;
    /// independent readers never consume each other's events. Seq grows
    /// monotonically; a retention gap is visible in the first returned seq.
    /// When/source use the keyboard Press clock and stamping authority.
    /// Window is the hit-tested target, or NONE outside eligible regions.
    /// Row/col are signed region-local cells, retained outside during drag.
    /// Action 0/1/2/3/4 is move/press/release/wheel/seek; button 0/1/2/3 is
    /// none/left/middle/right. Modifiers bits 1/2/4 are shift/control/alt.
    /// Dy/dx are signed cell scroll deltas, positive down/right; only wheel
    /// uses them. Host_momentum prevents a second kinetic animation.
    /// Mapping is the target's projection generation, not a Buffer byte.
    /// Seek is TUI scrollbar intent: row is a nonnegative logical source
    /// row; window must be live, col/button/deltas zero, momentum false.
    /// Its owner calls pointer_rows.seek; Stale drops without fallback.
    api pointer ver 1 {}
    record Event {
        seq: u64, when: u64, source: Rd, window: Rd, mapping: u64,
        row: i64, col: i64, action: u8, button: u8, modifiers: u8,
        dy: i64, dx: i64, host_momentum: bool
    }
}

declare! {
    use crate::chrome::rows::Position;
    use crate::folds::Closed;
    use crate::windows::windows::Facts;
    /// Companion declaration on each Client rows provider; rows v1 stays.
    ///
    /// Hit maps region-local cells to a source byte, including gutters,
    /// conceal, wrapping and virtual rows. Outside/source-less hits are
    /// Invalid; they never guess a byte. Scroll changes top by display rows,
    /// retaining the source cursor unless visibility requires adjustment.
    /// Seek moves the viewport to a logical source row (zero-based).
    /// Requests carry the Buffer/revision and mapping generation returned
    /// by metrics; mismatches are Stale, with no fallback. Values are READ
    /// calculations; the editing owner applies Position to its local View.
    /// Metrics top/visible/total count logical source rows, not bytes or
    /// virtual/wrapped rows; visible counts distinct intersecting source
    /// rows. Empty text has one logical row. Mapping changes with text,
    /// viewport, width, options, conceal or virtual-row projection.
    /// Fold resolves only a displayed fold-column +/- cell to its exact
    /// candidate range, Unsupported elsewhere. It shares every hit fence;
    /// the editing owner alone decides and applies the toggle.
    /// Facts is the immutable committed presentation snapshot consumed by
    /// windows.facts. The manager supplies its actual focused flag.
    /// Pan shifts by signed display cells (align 0), or places the cursor
    /// near the start/end (1/2). The drawer owns the new left column.
    /// Painted returns last-drawn metrics without revalidating live input.
    /// Settle is told the top that the editing owner takes for its View
    /// after a scroll, and the next frame starts there even if the View had
    /// that top before and was drawn elsewhere for its cursor. The answer is
    /// the source bytes where a cursor leaves that top alone.
    api pointer_rows ver 4 {
        0 hit(request: Hit) -> Position: READ;
        1 scroll(request: Scroll) -> Position: READ;
        2 seek(request: Seek) -> Position: READ;
        3 metrics() -> Metrics: READ;
        4 fold(request: Hit) -> Closed: READ;
        5 facts() -> Facts: READ;
        6 pan(request: Pan) -> Position: WRITE;
        7 painted() -> Metrics: READ;
        8 settle(top: u64) -> Room: READ;
    }
    record Stamp { over: Rd, head: u64, mapping: u64 }
    record Hit { stamp: Stamp, row: i64, col: i64 }
    record Scroll { stamp: Stamp, delta: i64 }
    record Pan { stamp: Stamp, delta: i64, align: u8, vertical: i64 }
    record Seek { stamp: Stamp, row: u64 }
    record Room { from: u64, till: u64 }
    record Metrics {
        stamp: Stamp, top: u64, visible: u64, total: u64
    }
}

declare! {
    /// Companion declaration on a window: non-text presentation binding.
    ///
    /// Source is a Plugin-owned READ cell offering display v1, encoded as
    /// display::Screen. The TUI paints its existing rows/runs as cells;
    /// looks are resolved look bits, not theme meanings. No drawing command
    /// language or pixel backend is introduced. NONE restores the grid View.
    /// Only the window's owning Plugin may bind; composition may also bind.
    /// Bind validates before replacing the source; source removal restores
    /// the grid and emits Modify. Current returns NONE for a grid window.
    api canvas ver 1 {
        0 bind(source: Rd) -> (): WRITE;
        1 current() -> Rd: READ;
    }
}

declare! {
    /// `/self/dev/scrolling`: Client presentation policy, not Vim options.
    ///
    /// Kinetic defaults false. Enable requires explicit user configuration.
    /// A key cancels animation; host momentum bypasses it. Coalesce wheel
    /// updates per frame while retaining the recorded pointer event order.
    /// Accepted changes emit Modify; invalid requests preserve the setting.
    api scrolling ver 1 {
        0 configure(kinetic: bool) -> (): WRITE;
        1 kinetic() -> bool: READ;
    }
}

declare! {
    /// `/self/<plugin>/windows`: composition-only window contexts.
    ///
    /// The Module starts once. Attach binds the named window's existing
    /// ask/size/input children and returns its Plugin View rd. Origin NONE
    /// creates the initial context; otherwise copy that window's local
    /// view/options while sharing Buffer and session services. Attach is
    /// atomic: failure leaves existing contexts unchanged. Detach releases
    /// one context, never its shared Buffer. Activate finishes the previous
    /// input block before changing context; passive View reads run no input.
    /// Check_detach performs no mutation. After successful checks, detach
    /// introduces no new refusal until a checked context changes; Core's
    /// change guard keeps it so. Group close checks every target first:
    /// First starts a group, and each answer is for closing the window with
    /// all windows asked for since, as they may be the last on one text.
    /// Only Client composition may call these operations; Plugins and
    /// remote callers are Denied. An unknown origin/window is Gone, an
    /// occupied attachment Busy. See windows.md for the lifecycle.
    api window_owner ver 2 {
        0 attach(request: Attach) -> Rd: WRITE;
        1 detach(window: Rd) -> (): WRITE;
        2 activate(window: Rd) -> (): WRITE;
        3 show(window: Rd) -> Rd: WRITE;
        4 check_detach(request: Check) -> (): READ;
    }
    record Attach { window: Rd, origin: Rd }
    record Check { window: Rd, first: bool }
}

declare! {
    use crate::window::Size;
    /// Composition-bound Client geometry, supplied by the TUI for cells.
    ///
    /// Dev owns tree/focus intent; this provider owns cell allocation,
    /// minima, neighbours, hit-testing and resize/fit clamping. Every method
    /// is a READ calculation with no layout/model mutation. Tree.revision
    /// must match the manager snapshot or return Stale. Zoom NONE uses the
    /// full tree. Allocate returns at most 256 rectangles per transport
    /// page, never a window-count cap: after NONE starts traversal, next
    /// NONE ends it. Continue with after=next and the identical Tree.
    /// Neighbour returns the original window when no neighbour exists;
    /// hit returns NONE over separators/outside. Split refuses Busy before
    /// any attachment if the source allocation cannot fit both children.
    /// Resize/fit return all changed ancestor fractions in paged Weights.
    /// After NONE starts; continue after=next with the identical request.
    /// Next is the last returned branch, NONE ends. Empty means no change.
    /// Core collects and validates all pages before committing any weights.
    /// Fit with axis and size zero requests the focus layout. On axes
    /// 1 and 2, size zero requests the maximum. Invalid
    /// axes/directions/trees are Invalid; unsupported sizes are Busy.
    /// Bind once through windows.geometry using Client composition alone.
    /// Modal identifies the frontmost input-capturing placed window,
    /// or NONE. Resolution uses the same bounds as painting.
    api geometry ver 2 {
        0 allocate(request: Page) -> Rects: READ;
        1 neighbour(request: Neighbour) -> Rd: READ;
        2 hit(request: Hit) -> Rd: READ;
        3 resize(request: Resize) -> Weights: READ;
        4 fit(request: Fit) -> Weights: READ;
        5 split(request: Split) -> Weights: READ;
        6 bounds() -> Size: READ;
        7 equalize(request: Equalize) -> Weights: READ;
        8 modal(tree: Tree) -> Rd: READ;
    }
    record Tree { root: Rd, revision: u64, zoom: Rd, size: Size }
    record Page { tree: Tree, after: Rd }
    record Rect { window: Rd, row: u64, col: u64, rows: u64, cols: u64 }
    record Rects { items: [Rect; 256], next: Rd }
    record Neighbour { tree: Tree, window: Rd, direction: utf8(8) }
    record Hit { tree: Tree, row: u64, col: u64 }
    record Resize { tree: Tree, window: Rd, cols: i64, rows: i64, after: Rd }
    record Fit { tree: Tree, window: Rd, axis: u8, size: u64, after: Rd }
    record Split {
        tree: Tree, window: Rd, axis: u8, before: bool, size: u64, after: Rd
    }
    record Weight { node: Rd, share: u64, total: u64 }
    record Weights { items: [Weight; 256], next: Rd }
    record Equalize { tree: Tree, after: Rd }
}

declare! {
    /// Per-window `decoration`: floating border and title presentation.
    ///
    /// Border is empty or eight single-cell glyphs clockwise from NW.
    /// Title requires a border; its controls are shown (`^[`). Look has
    /// resolved style bits. Float dimensions describe content; borders are
    /// outside. Configure on a tiled window is Invalid. Accepted writes
    /// announce decoration/window Modify; only border presence changes
    /// layout revision.
    ///
    /// ```ignore
    /// use client.window_looks
    /// window_looks.current (window_looks.at /self/dev/windows/1/decoration)
    /// ```
    api window_looks ver 1 {
        0 configure(value: Decoration) -> (): WRITE;
        1 current() -> Decoration: READ;
    }
    record Decoration { border: [utf8(8); 8], title: utf8(256), look: u64 }
}

declare! {
    /// Submit a raw command line to the focused editing window.
    /// A Plugin may call this API on /self/dev/windows. The Client routes
    /// to the declared provider on the window owner. The editor owns the
    /// syntax and effects. A Plugin with WRITE on /self/dev/windows can
    /// run a submitted line with the user's authority in that window.
    /// Acceptance reserves the next input boundary.
    /// Feedback appears on that window's row. Gone means the window closed,
    /// Stale means focus moved, Busy means a line is already pending and
    /// Unsupported means the owner has no command-line provider.
    api command_line ver 1 {
        0 submit(request: Line) -> (): WRITE;
    }
    record Line { window: Rd, text: utf8(65536) }
}
