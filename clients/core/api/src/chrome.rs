//! Contracts shared by chrome Plugins and their Client host.
//!
//! The Client provides region bindings and facts. See the contract
//! in `clients/core/api/chrome.md` for ownership and presentation.
//!
//! ```
//! use reovim_client_api::{NONE, chrome::regions::Context};
//! let context = Context {
//!     mode: NONE, pending: NONE, recording: NONE, search: NONE,
//!     keymap: NONE, options: NONE, folds: NONE,
//! };
//! assert_eq!(context.search, NONE);
//! ```

use alloc::format;
use alloc::string::String;

use reovim_kernel_interface::Error;
use reovim_sdk::declare;

use crate::Key;

declare! {
    use crate::resolver::Input;
    /// `/self/dev/regions`: attach a chrome Plugin's View to a region.
    ///
    /// `attach` returns the region rd, with `ask`, `size`, `view`
    /// and `input/keyboard` children bound by the host. `view` serves
    /// `window::View` bytes.
    /// `role` is `bufferline`, `statusline`, `minibuffer`, `notification`,
    /// `picker` or `whichkey`. Other roles are Invalid. An attachment belongs
    /// to its View's Plugin and ends when that Plugin is unloaded.
    /// Reattaching the same View updates its role without another region.
    /// A conflicting attachment for an occupied role is Busy.
    ///
    /// The host owns focus. `focus(view)` requests keyboard focus for
    /// an attached minibuffer or picker; NONE restores the originating
    /// window.
    /// Other Views are Invalid. Focus never changes that window's identity.
    /// The main host records inputs before `route`; a focused minibuffer's
    /// View receives each complete Input through resolver::resolve and
    /// returns Nothing. With no focused minibuffer, route returns false.
    /// The tui allocates rows and clips; a Plugin specifies no coordinates.
    ///
    /// Each editing window's `context` is a READ cell of `Context`:
    /// source Rds, NONE when absent. Mode is UTF-8 text; pending is
    /// showcmd text, and on a second line what gives way to a message
    /// that has no room beside it; recording is register text or
    /// empty; search is an encoded Rd of a search being filled, or
    /// NONE. Completion, cancellation or replacement clears that
    /// source. Changes to a source or its binding emit Modify on that
    /// source or context.
    /// Keymap and options name declared keymap and view_options sources;
    /// NONE means the active provider does not support that contract.
    /// Folds names the window owner's declared folds READ snapshot;
    /// NONE means unsupported. Its revision fences closed intervals.
    ///
    /// ```ignore
    /// use client.regions
    /// regions.attach (regions.at /self/dev/regions)
    ///     "statusline" /self/statusline/view
    /// ```
    api regions ver 3 {
        0 attach(args: Attachment) -> Rd: WRITE;
        1 focus(view: Rd) -> (): WRITE;
        2 route(input: Input) -> bool: WRITE;
    }
    record Attachment { role: utf8(16), view: Rd }
    record Context {
        mode: Rd, pending: Rd, recording: Rd, search: Rd,
        keymap: Rd, options: Rd, folds: Rd
    }
}

declare! {
    /// `/self/minibuffer/line`: the shared shell line in its own region.
    ///
    /// `owner` offers the `prompt` api and retains the operation,
    /// count, return mode and preview origin. `prompt` is display text
    /// such as `:`, `/` or `?`; `history` names the owner's history
    /// namespace and `text` is the initial editable line.
    /// The minibuffer holds sh::Line, history and completion, requests
    /// focus while open, and returns focus on submit or cancellation.
    /// A second open while one is active is Busy. Invalid owners and
    /// invalid text are refused before changing the active session.
    /// Owner removal cancels the session and restores window focus.
    ///
    /// ```ignore
    /// use client.minibuffer
    /// minibuffer.open (minibuffer.at /self/minibuffer/line)
    ///     /self/editor/prompt ":" "command" ""
    /// ```
    api minibuffer ver 1 {
        0 open(args: Open) -> (): WRITE;
    }
    record Open {
        owner: Rd, prompt: utf8(64), history: utf8(64), text: utf8(4096)
    }
}

declare! {
    /// The originating host's minibuffer callbacks, on `Open.owner`.
    ///
    /// `changed` supplies the complete edited line for preview;
    /// `submit` supplies it once to commit; `cancel` restores the
    /// saved origin. The minibuffer releases its mutable state before
    /// calling the owner. The owner uses the existing Command/shell
    /// and search::seek doors; no resolver state crosses this api.
    /// A rejected change leaves the session open. Submit and cancel
    /// end it, including when the callback fails; failures are reported.
    /// Empty lines are valid. Calls without an active session are Invalid.
    /// `complete` returns normalized `text`, then candidates replacing
    /// the token from byte `from` in that text,
    /// as sh::Completion does; `form` is one candidate's usage or empty.
    /// The owner supplies style-specific choices and existing shell
    /// completion; the minibuffer owns menu selection and line history.
    /// PATH/cwd come from the owner's existing env, not another Open field.
    ///
    /// ```ignore
    /// use client.prompt
    /// prompt.changed (prompt.at /self/editor/prompt) "needle"
    /// ```
    api prompt ver 1 {
        0 changed(text: utf8(4096)) -> (): WRITE;
        1 submit(text: utf8(4096)) -> (): WRITE;
        2 cancel() -> (): WRITE;
        3 complete(text: utf8(4096)) -> Completion: READ;
    }
    record Completion {
        text: utf8(4096), from: u64,
        candidates: [utf8(4096); 1024], form: utf8(4096)
    }
}

declare! {
    #[allow(unused_imports, unused_variables)]
    /// `/self/<plugin>/messages`: a sequence-addressed READ stream.
    ///
    /// A read at a sequence returns complete encoded Message records
    /// from there, concatenated without a collection prefix; an empty
    /// read means caught up. Each append emits Modify. Sequences only
    /// increase; a bounded source drops its oldest entries, and a
    /// reader detects a gap when the first retained seq exceeds its
    /// cursor, as with /sys/log. A read too small for the next whole
    /// record is Invalid and consumes nothing.
    /// `level` uses sdk::log::LEVELS (0 through 7); `text` is UTF-8.
    /// Info identifies the source; no Plugin name is copied into messages.
    ///
    /// ```
    /// use reovim_client_api::chrome::messages::Message;
    /// let warning = Message { seq: 1, level: 4, text: "missing".into() };
    /// assert_eq!(warning.level, 4);
    /// ```
    api messages ver 1 {}
    record Message { seq: u64, level: u8, text: utf8(4096) }
}

declare! {
    /// The attached notification View offers its next visibility deadline.
    /// Host monotonic nanoseconds, read through `/self/dev/clock`, are
    /// independent of Kernel log timestamps. Zero means no expiry.
    /// The drawer caches this deadline and reads the View once when due;
    /// that expiry read performs no source reads or wire operations.
    ///
    /// `remember` records a message, displayed or not, in history without
    /// changing visibility or expiry. The source is a single label and the
    /// level is a syslog severity (0 through 7).
    ///
    /// ```
    /// use reovim_client_api::chrome::notification;
    /// use reovim_kernel_interface::Rights;
    /// let decl = notification::decl();
    /// assert_eq!(decl.api, "notification");
    /// let write = decl.methods.iter().find(|m| m.name == "remember");
    /// let write = write.unwrap();
    /// assert_eq!(write.number, 1);
    /// assert_eq!(write.right, Rights::WRITE);
    /// ```
    api notification ver 1 {
        0 deadline() -> u64: READ;
        1 remember(entry: Entry) -> (): WRITE;
    }
    record Entry { source: utf8(64), level: u8, text: utf8(4096) }
}

declare! {
    /// Focusable picker with owner-retained identities. Static sources keep
    /// local subsequence ranking. Live sources preserve producer order;
    /// query callbacks only queue work, never perform source I/O.
    /// Start returns a provider-global increasing epoch. Live query edits
    /// allocate a fresh epoch, disable selection and queue owner.query.
    /// Replace accepts that epoch; valid=false keeps last-valid rows
    /// disabled. Old batches/actions/previews are discarded quietly.
    /// Bounds: 16,384 entries, 16 MiB candidate data, query 256 bytes.
    /// Invalid identities/aggregate overflow cancel and restore focus.
    api picker ver 3 {
        0 children(args: Open) -> u64: WRITE;
        1 items(args: Items) -> u64: WRITE;
        2 start(args: Start) -> u64: WRITE;
        3 append(args: Batch) -> (): WRITE;
        4 cancel(args: Cancel) -> (): WRITE;
        5 replace(args: Replacement) -> (): WRITE;
        6 preview(args: Preview) -> (): WRITE;
    }
    record Start { owner: Rd, prompt: utf8(64), live: bool }
    record Batch {
        owner: Rd, epoch: u64, items: [Item; 2048], done: bool,
        status: utf8(256)
    }
    record Replacement {
        owner: Rd, epoch: u64, items: [Item; 2048], done: bool,
        valid: bool, status: utf8(256)
    }
    record Preview { owner: Rd, epoch: u64, id: u64, text: utf8(4096) }
    record Cancel { owner: Rd, epoch: u64 }
    record Open { owner: Rd, source: Rd, prompt: utf8(64) }
    record Items { owner: Rd, prompt: utf8(64), items: [Item; 16384] }
    record Item { id: u64, text: utf8(1024), doc: utf8(4096) }
}

declare! {
    /// Owner callbacks run without borrowed picker state. Query/preview
    /// callbacks only queue work for later owner turns. Choose/cancel carry
    /// the session epoch; owners discard obsolete actions. Identity is an
    /// opaque supplied id or a child Rd, never parsed display text.
    api pick_owner ver 2 {
        0 choose(args: Choice) -> (): WRITE;
        1 cancel(epoch: u64) -> (): WRITE;
        2 query(args: Query) -> (): WRITE;
        3 preview(args: Choice) -> (): WRITE;
    }
    record Choice { epoch: u64, id: u64 }
    record Query { epoch: u64, text: utf8(256) }
}

declare! {
    /// Typed continuations beside the keymap's existing replay-script bytes.
    /// The owner filters actual held keys using its normal Leader and
    /// resolution order. A zero since shows bindings at once. Prefix is
    /// display text, truncated if needed; it is never executable identity.
    /// `since` is Host monotonic ns, zero when no prefix is held. Prefix,
    /// binding and Leader changes emit Modify. Hints are passive.
    /// The map holds at most 4096 bindings and 4 MiB encoded binding data.
    /// Doc is the optional third bind argument; empty docs use command
    /// metadata's first line, then the bound line. There is one bind door.
    /// Keys show the next input or the exact held binding. A disabled
    /// key is for orientation only. Groups have an empty command line.
    api keymap ver 2 {
        0 current() -> Hints: READ;
    }
    record Hints {
        prefix: utf8(4096), since: u64, bindings: [Binding; 4096]
    }
    record Binding {
        keys: utf8(64), line: utf8(4096), doc: utf8(256),
        enabled: bool
    }
}

declare! {
    /// The passive which-key View's next deadline in Host monotonic ns.
    /// The prefix delay is 200 ms, for presentation only. Zero means none.
    /// The drawer caches the deadline, shortens its poll wait, and reads
    /// the View when due. Prefix changes arrive through Modify; no tick
    /// or source polling is required. The which-key Plugin provides it.
    api whichkey ver 1 {
        0 deadline() -> u64: READ;
    }
}

declare! {
    /// A coherent typed snapshot of the active provider's option cells.
    /// The option owner alone writes; accepted changes emit Modify on the
    /// changed cell and container. The drawer caches Values between changes.
    /// Existing five text cells retain their encoding and set semantics.
    /// New scalar cells are bool 0/1 or unsigned decimal with a newline;
    /// colorcolumn is comma-separated; listchars is encoded Listchars.
    /// Blank modes: 0 ordinary whitespace, 1 glyph, 2 color its cell.
    /// Styles are sgr meanings, never resolved look bits. Exact defaults,
    /// validation, scope and geometry are owned by `view-options.md`.
    /// Values.break_words is the user-facing linebreak option cell.
    /// Defaults preserve the existing editing journey.
    api view_options ver 6 {
        0 snapshot() -> Values: READ;
    }
    record Values {
        number: bool, relativenumber: bool, wrap: bool, break_words: bool,
        cursorline: bool, indentguides: bool, paint_brackets: bool,
        hide_markers: bool, syntax: bool,
        colorcolumn: [u64; 64], scrolloff: u64,
        list: bool, listchars: Listchars, signcolumn: utf8(8),
        foldlevel: u64, foldcolumn: u64, tabstop: u64, shiftwidth: u64,
        foldmethod: utf8(8), foldignore: utf8(256),
        align_continuations: bool, continuation_mark: utf8(4), side_margin: u64
    }
    record Listchars {
        space: Blank, trail: Blank, tab: Blank, lf: Blank, crlf: Blank
    }
    record Blank { mode: u8, glyph: utf8(16), style: u64 }
}

declare! {
    /// The editing window's Client-owned source-to-display row mapping.
    /// `advance` is screen-row motion; logical j/k remains the owner policy.
    /// Over/head must match the current draft/revision or return Stale.
    /// Without History, head is the draft's content generation.
    /// At/cursor/top are UTF-8 source byte boundaries; delta is signed rows.
    /// Want is empty to infer at, or one screen column; u64::MAX
    /// retains end-of-line intent.
    /// Virtual rows consume display distance but are not destinations;
    /// skip/clamp unaddressable targets in the motion's direction.
    /// The drawer and this service share one row builder; changes to
    /// width/options/geometry or virtuals invalidate its mapping.
    /// After a draft change, a bound fold snapshot may need the normal
    /// editing-owner turn before it matches. Advance returns Stale until
    /// that preparation completes, even for a current Buffer head. Reads
    /// never advance the owner; retain ordered input and retry normally.
    /// The motion owner applies the result and retains operator/selection
    /// semantics. No Kernel coordinate, window or display record changes.
    /// Client composition binds a provider through window.layout.
    api rows ver 1 {
        0 advance(request: Move) -> Position: READ;
    }
    record Move { over: Rd, head: u64, at: u64, delta: i64, want: [u64; 1] }
    record Position { cursor: u64, top: u64, want: u64 }
}

declare! {
    /// Client-owned theme data at /self/dev/theme, resolved by sdk sgr.
    /// Meanings use canonical names; captures omit @ and use dotted-parent
    /// fallback. Styles are packed look bits, not semantic meaning ids.
    /// Replacement applies over the sdk default, not the preceding theme.
    /// Duplicate names/invalid bits are Invalid and preserve the old theme.
    /// MARKER keeps HIDDEN; theme changes cannot alter source row geometry.
    /// Accepted replacement emits Modify and redraws every Client region.
    /// The Client installs its provider; sgr resolves one Client palette.
    api theme ver 1 {
        0 set(value: Theme) -> (): WRITE;
        1 current() -> Theme: READ;
    }
    record Theme {
        name: utf8(64), meanings: [Entry; 256], captures: [Entry; 1024]
    }
    record Entry { name: utf8(128), style: u64 }
}

impl Default for view_options::Values {
    fn default() -> Self {
        let blank = |glyph: &str| view_options::Blank {
            mode: 1,
            glyph: glyph.into(),
            style: reovim_sdk::sgr::WHITESPACE,
        };
        Self {
            number: false,
            relativenumber: false,
            wrap: false,
            break_words: false,
            align_continuations: true,
            continuation_mark: "↪".into(),
            cursorline: false,
            indentguides: true,
            paint_brackets: true,
            hide_markers: true,
            syntax: true,
            colorcolumn: alloc::vec::Vec::new(),
            scrolloff: 0,
            side_margin: 8,
            list: false,
            listchars: view_options::Listchars {
                space: blank("·"),
                trail: view_options::Blank { mode: 0, ..blank("·") },
                tab: blank(">-"),
                lf: blank("$"),
                crlf: blank("^M"),
            },
            signcolumn: "auto".into(),
            foldlevel: 99,
            foldcolumn: 0,
            tabstop: 8,
            shiftwidth: 8,
            foldmethod: "marker".into(),
            foldignore: "#".into(),
        }
    }
}

/// What is said where a paste does not fit on the line it is typed on.
pub const TOO_LONG: &str = "E: the paste is too long for this line";

/// The line of a paste that goes in where one line is typed, and what to
/// say when there are more. The newline that ends the text begins none.
///
/// ```
/// use reovim_client_api::chrome::first_line;
/// assert_eq!(first_line("ab\n"), ("ab", None));
/// let said = String::from("only the first of 2 lines went in");
/// assert_eq!(first_line("ab\ncd\n"), ("ab", Some(said)));
/// ```
#[must_use]
pub fn first_line(text: &str) -> (&str, Option<String>) {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let Some((first, rest)) = text.split_once('\n') else {
        return (text, None);
    };
    let count = rest.split('\n').count() + 1;
    (first, Some(format!("only the first of {count} lines went in")))
}

/// Type `text` with `route` where there is room for all of it, and say so.
///
/// A line that refuses a char is full: the chars before it are taken out
/// again, so that no part of a paste is run.
///
/// ```
/// use reovim_client_api::{Key, chrome::paste_whole};
/// use reovim_kernel_interface::Error;
/// let mut line = String::from("ab");
/// let mut route = |key| {
///     match key {
///         Key::Char(_) if line.len() == 4 => return Err(Error::Invalid),
///         Key::Char(c) => line.push(c),
///         _ => drop(line.pop()),
///     }
///     Ok(true)
/// };
/// assert_eq!(paste_whole("cde", &mut route), Ok(false));
/// assert_eq!(paste_whole("cd", &mut route), Ok(true));
/// assert_eq!(line, "abcd");
/// ```
///
/// # Errors
///
/// What `route` gives for another reason than a full line.
pub fn paste_whole(
    text: &str,
    mut route: impl FnMut(Key) -> Result<bool, Error>,
) -> Result<bool, Error> {
    let sent = text.chars().try_fold(0, |sent, c| {
        route(Key::Char(c)).map_err(|error| (sent, error))?;
        Ok(sent + 1)
    });
    let sent = match sent {
        Ok(_) => return Ok(true),
        Err((sent, Error::Invalid | Error::NoSpace)) => sent,
        Err((_, error)) => return Err(error),
    };
    for _ in 0..sent {
        route(Key::Backspace)?;
    }
    Ok(false)
}
