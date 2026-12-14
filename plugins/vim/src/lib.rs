#![no_std]
#![forbid(unsafe_code)]
//! Vim: keys in, calls out, over the text and the cursor it holds; a
//! Module a Client loads.
//!
//! The engine below is pure: a key becomes an `Effect`, which is what
//! the keys asked for and has already happened to Vim's own copy of
//! the text. plugin.rs is what performs one: the edits go to the
//! Buffer, the undo to its history, the save to its source, and what
//! it all looks like is the View the region's one read answers with.
//! Nothing of the screen is Vim's: it keeps the first line shown and
//! the cursor, and the Client turns those into cells.
//!
//! The text is the Buffer's bytes. A `\n` ends a line; the last one
//! ends the last line rather than starting an empty one, as Vim has
//! it, and a text without one is a last line without an end.

extern crate alloc;

pub mod bins;
mod command;
mod folds;
mod global;
mod jumps;
mod keymap;
mod macros;
mod marks;
mod motion;
mod object;
mod operator;
mod paging;
pub use paging::{PageWant, Paging, PreparedPage};
mod readback;
mod references;
mod replace;
mod rows;
mod scrolling;
mod search;
pub use references::heading_line;
pub mod options;
pub mod tab_command;
mod tree;
mod view_options;
pub mod window_command;
pub mod windows;
pub use tree::{TreeObject, TreeWant};
mod visual;
mod word;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub use command::ex_parts;
pub use folds::FoldStep;
pub use macros::BUDGET;
pub use marks::Pos;
pub use operator::Motion;
pub use options::completions as options;
pub use reovim_client_api::{Key, notation};
pub use rows::{RowWant, Scroll};
/// How far the search Module's fill got, which the host hands over
/// beside the matches themselves: see [`Vim::matched`].
pub use search::Filled;
pub use visual::Visual;

use reovim_client_api::resolver::Outcome;
/// The declared records an [`Effect`] carries: a line for the shell
/// and the keys a replay feeds back, which are the resolver
/// contract's own. What an effect asks of the text, of another
/// Buffer or of the search Module is Vim's own type below, or the
/// api of whatever serves it — nothing of that is in a contract
/// about resolving.
pub use reovim_client_api::resolver::{Command, Fed, Reply, State};

use jumps::{Jump, Jumps};
use keymap::{Fact, Held, Keymap};
use marks::Marks;
use operator::{Find, Operator};
use reovim_client_api::keyboard::Press;
use reovim_client_api::resolver::Input;
use reovim_client_api::{
    BAR, BLOCK, MATCH, NONE, SELECTION, mode, origin, reply, window,
};
use reovim_kernel_interface::{Error, Rd};
use search::{Found, SPANS, Search};
use visual::{BlockInsert, Selection};

/// A byte count as the engine counts them, from the `u64` a record
/// spells it in: the records are 64-bit whatever the machine is, and
/// a count past what a `usize` holds is that bound.
pub(crate) fn counted(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// One behaviour reovim's default has of its own, where nvim has
/// another: the keys it is on, what they do here, and what they do
/// under `:set vi`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Divergence {
    /// The keys the two ways part on.
    pub keys: &'static str,
    /// What the default does, which is reovim's own style.
    pub ours: &'static str,
    /// What `:set vi` does instead, which is nvim's way.
    pub vi: &'static str,
}

/// Every behaviour the default has of its own: the one list of them,
/// so none is hidden. `:set vi` takes each back to nvim's way, and
/// `:help divergences` prints the table.
///
/// A row is documentation; the switch is the branch on
/// `Options::vi` at the one place the behaviour lives. A divergence
/// added without its row, or a row without its branch, is the pinned
/// count in tests/tab.rs to change on purpose.
///
/// The three Vim-versus-nvim divergences the corpus carries (`Y`, the
/// column a file opens at, `Vjd` under `nostartofline`) are Vim's
/// against nvim's, not reovim's: the default follows nvim on all
/// three, so `:set vi` leaves them alone and they are no rows.
pub const DIVERGENCES: &[Divergence] = &[Divergence {
    keys: "Tab on the : line",
    ours: "the name expanded, with the usage line it declares",
    vi: "the wildmenu, one candidate as several, and no help",
}];

/// What a name of Vim's says of a Buffer over nothing: a write has
/// no file to write and a point has no path to name.
pub const E32: &str = "E32: No file name";

/// One change to the text, already made in Vim: `len` bytes at `at`
/// become `text`.
///
/// `join` says the change belongs to the revision before it, which
/// is what makes one insert session one undo step. The record that
/// goes down is the region's own (modules/text's `Edit`); this is
/// Vim's, and the revision bit is Vim's to say.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Edit {
    pub at: u64,
    pub len: u64,
    pub text: String,
    pub join: bool,
}

/// A file to show: the path as the person spelled it, and the bang
/// that goes past a modified draft.
///
/// Whether a `PATH:LOCATOR` is one name or two is settled over the
/// tree, which is the host's, so no locator rides here. It is what
/// an `open::Ask` needs of Vim and no more.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Open {
    pub path: String,
    pub bang: bool,
}

/// How exactly a [`Goto`] lands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Land {
    /// On the line, at whatever column the line's own first byte is.
    #[default]
    Line,
    /// On the line and the column both, as a mark remembered them.
    Exact,
    /// On the line, at the column a walk from its start reaches,
    /// which is where a jump list's own step left off.
    Walked,
}

/// A file mark or a jump list entry whose source is not the loaded
/// Buffer's: the source to show, where in it to stand, and how it
/// lands there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Goto {
    pub over: Rd,
    pub pos: Pos,
    pub land: Land,
}

/// What a search asks the Module for.
///
/// The pattern and the two case flags a `search::Seek` takes, the
/// byte to fill from, and the `epoch` of the list being filled,
/// which is the wait a [`Vim::matched`] answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Want {
    pub pattern: String,
    pub ignorecase: bool,
    pub smartcase: bool,
    pub from: u64,
    pub epoch: u64,
}

/// One change to the text, as the engine counts bytes.
#[must_use]
pub const fn edited(at: usize, len: usize, text: String, join: bool) -> Edit {
    Edit { at: at as u64, len: len as u64, text, join }
}

/// A file to show, by the path as the person spelled it and the
/// bang (see [`Effect::Open`]).
#[must_use]
pub const fn asked(path: String, bang: bool) -> Open {
    Open { path, bang }
}

/// What a key did, before the calls it asks for are made.
///
/// The enum is Vim's own, and so is every payload that is not the
/// contract's: the host performs one by matching it, which is the
/// check that each is performed. A second resolver in the same
/// Client answers its own, and what the two share is the contract —
/// keys in, a line for the shell, a mode, a reply to a wait.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// A semantic window operation; the Client owns geometry.
    Window(window_command::WindowCommand),
    /// A semantic tab operation; Client composition retains its layouts.
    Tab(tab_command::TabCommand),
    /// Ask the host's declared insert resolver, then resume with
    /// [`Vim::resolved`]. No engine borrow crosses the external call.
    Resolve(Input),
    /// Delegate an accepted insert scalar to the optional Client pair policy.
    Pair(char),
    /// Finish recording the named macro from the host's input stream.
    Recorded(char),
    /// Keys for the host's queue, never keyboard writes: a macro's
    /// run, or, with the flag, the keys `.` answered, which run as a
    /// repeat's. The records' `Fed { keys, repeat }`.
    ///
    /// The host makes an [`Input`] of each, carrying the press of the
    /// key that made them — the `@a` or the `.` — so no clock and no
    /// source is invented. The engine replays nothing itself, so a
    /// key of them that cannot be answered in its turn is an `Effect`
    /// like any other.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Effect, Fed, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// // The host captured and stored the recorded keys.
    /// vim.recorded_keys('a', &[Key::Char('x').code()]);
    /// vim.key(keyed(Key::Char('@'), origin::TYPED, &none));
    /// assert_eq!(vim.key(keyed(Key::Char('a'), origin::TYPED, &none)),
    ///     Effect::Fed(Fed { keys: vec![u64::from('x')], repeat: false }));
    /// ```
    Fed(Fed),
    Nothing,
    /// The cursor or the mode moved; the text did not.
    Moved,
    /// The changes the key made, in the order they are to go down;
    /// one key makes one of them, and a repeat's run makes several.
    Edits(Vec<Edit>),
    Undo,
    Redo,
    /// `:w`; `true` for `:w!`, which writes over a file that appeared
    /// under the name a Buffer over nothing was opened with.
    Save(bool),
    /// `:w NAME`: the draft written to that file, resolved under the
    /// directory the Client started Vim in; `true` for `:w! NAME`.
    SaveAs(String, bool),
    /// Write to the optional name, then leave after durable success.
    WriteQuit {
        path: String,
        bang: bool,
        only_changed: bool,
    },
    Quit(Quit),
    /// Navigate the Client's source-backed drafts, retaining unsaved text.
    Switch(Switch),
    /// Close a draft by its decimal tree name; empty means current.
    /// The bool forces departure from a modified draft. Closing the
    /// current draft is deferred until its stay has ended.
    Close(String, bool),
    /// Print the source-backed drafts, current/alternate flags and names.
    List,
    /// Write the modified current draft and retained source-backed drafts.
    /// Report every refusal and attempt each remaining draft in order.
    /// A bang permits overwriting changed or write-protected sources.
    SaveAll(bool),
    /// `:exp[lore][!] [NAME]`: the Client asked to show an rd in this
    /// region, in the Plugin its table gives that rd's shape. The
    /// record's `path`, resolved as `:w NAME` is, or the directory
    /// the file is in where it is empty; `bang` for `:explore!`,
    /// which goes although the draft is unsaved.
    Explore(Open),
    /// `:e[dit][!] PATH`: the same ask over the file the record's
    /// `path` holds, which comes back a Vim of its own. A missing
    /// ordinary path opens a named draft without creating the file.
    /// The record carries no locator: whether a `PATH:LOCATOR` is
    /// one name or two is settled over the tree, which is the host's.
    Open(Open),
    /// Follow the position named at the cursor, as in normal-mode `gd`.
    GoToPosition,
    /// Edit the reference at the cursor, as in normal-mode `gF`.
    FileAtCursor,
    /// Read the current file again. Only `:e!` may discard local edits.
    /// A stale Client takes the shared head on forced reload.
    Reload(bool),
    /// A command line for the host, preserving Ex address and bang text.
    /// The host expands abbreviations, sets the surface environment and
    /// quotes the final string argument for its command service.
    Command(Command),
    /// `:cli[!]`: a shell in a region of its own, asked for by name
    /// over where the `:` line's own lines stand. `true` for `:cli!`,
    /// which goes although the draft is unsaved.
    Cli(bool),
    /// A put wants the clipboard's text: the continuation a
    /// [`Reply`] of kind `PASTED` answers it by.
    Clipboard(u64),
    /// A search key the list Vim holds cannot answer: the list to
    /// fill, which the Plugin opens over its draft and reads. A call
    /// of [`Vim::matched`] on the want's own `epoch` finishes it,
    /// running the motion that waited again.
    Search(Want),
    /// Read the shared syntax view and resume with `tree_found`.
    Tree(TreeWant),
    /// Resolve a wrapped screen-row motion, retaining pending policy.
    Rows(RowWant),
    /// Read a fixed-row window before completing a logical motion.
    Page(PageWant),
    /// A file mark or a jump list entry whose source is not the
    /// loaded Buffer's: the source to show here instead, and the
    /// position and how it lands, for the Plugin to read into
    /// `arrive` once the ask has gone out; see that field for the
    /// rest of the story.
    Goto(Goto),
}

/// How a quit was asked for; what it does with unsaved changes
/// depends on the Buffer's revisions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Quit {
    /// `:q`: refused with E37 while there are unsaved changes.
    Ask,
    /// `:q!`, `ZQ`: abandon the last view and follow hidden changes.
    Force,
    /// `:wq`, `:x`, `ZZ`: write this draft, then check the others.
    /// Another modified draft refuses exit and becomes current.
    Write,
    /// `:cq`: exit 1, so the caller uses nothing.
    Abort,
    /// `:qall[!]`: check all drafts unless forced. A true argument
    /// permits exit without writing any of their modifications.
    All(bool),
    /// `:wqall`: attempt each modified draft in order and
    /// leave only after every required write is durable. Unchanged
    /// unnamed and missing-file drafts require no write.
    WriteAll(bool),
}

/// A request to select a retained source-backed draft.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Switch {
    /// The following source-backed draft, wrapping at the end.
    Next,
    /// The preceding source-backed draft, wrapping at the start.
    Previous,
    /// A decimal name under `/self/dev/buffers`, or `#` for the alternate.
    /// This is a Client draft name, not a source rd or filesystem path.
    Named(String),
    /// The source last left for another source; a source-less draft
    /// never becomes the alternate, and a missing alternate is E23.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Effect, Switch, Vim, keyed};
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// for key in [Key::Ctrl('^'), Key::Ctrl('6')] {
    ///     assert_eq!(Vim::default().key(keyed(key, origin::TYPED, &none)),
    ///         Effect::Switch(Switch::Alternate));
    /// }
    /// ```
    Alternate,
}

/// The jump to `pos` of `over`, landing as `land` says.
pub(crate) const fn going(over: Rd, pos: Pos, land: Land) -> Goto {
    Goto { over, pos, land }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    /// Type over existing scalars until Esc.
    ///
    /// ```
    /// use reovim_plugin_vim::Mode;
    /// assert_eq!(Mode::Replace.name(), "replace");
    /// ```
    Replace,
    Command,
    Visual(Visual),
    /// Navigate and arrange windows until Escape.
    ///
    /// ```
    /// assert_eq!(reovim_plugin_vim::Mode::Window.name(), "window");
    /// ```
    Window,
}

impl Mode {
    /// Its number in a [`State`], which is the api's own
    /// ([`mode`]): a reader that is not Rust
    /// has the record and the declaration, never this enum, and
    /// `/self/vim/mode` spells the name back from the number.
    #[must_use]
    pub const fn code(self) -> u64 {
        match self {
            Self::Normal => mode::NORMAL,
            Self::Insert => mode::INSERT,
            Self::Replace => mode::REPLACE,
            Self::Window => mode::WINDOW,
            Self::Command => mode::COMMAND,
            Self::Visual(Visual::Char) => mode::VISUAL,
            Self::Visual(Visual::Line) => mode::VISUAL_LINE,
            Self::Visual(Visual::Block) => mode::VISUAL_BLOCK,
        }
    }

    /// The mode a [`State`]'s `mode` names; `Normal` for a number no
    /// mode has, a record being read as far as it is understood.
    #[must_use]
    pub const fn of(code: u64) -> Self {
        match code {
            mode::INSERT => Self::Insert,
            mode::REPLACE => Self::Replace,
            mode::WINDOW => Self::Window,
            mode::COMMAND => Self::Command,
            mode::VISUAL => Self::Visual(Visual::Char),
            mode::VISUAL_LINE => Self::Visual(Visual::Line),
            mode::VISUAL_BLOCK => Self::Visual(Visual::Block),
            _ => Self::Normal,
        }
    }

    /// The mode's name, which `/self/vim/mode` reads. It is a name and
    /// not the status row's words: a reader that wants `-- INSERT --`
    /// is drawing a statusline and can spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Insert => "insert",
            Self::Replace => "replace",
            Self::Window => "window",
            Self::Command => "command",
            Self::Visual(Visual::Char) => "visual",
            Self::Visual(Visual::Line) => "visual line",
            Self::Visual(Visual::Block) => "visual block",
        }
    }
}

/// What a register holds: text, and its shape.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Register {
    pub text: String,
    pub kind: Kind,
}

/// The shape of a register's text: chars, whole lines, or a block of
/// columns, whose lines the text holds joined by newlines.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Kind {
    #[default]
    Char,
    Line,
    Block,
}

/// What a normal-mode command has typed so far.
#[derive(Debug, Default)]
struct Pending {
    /// Digits before C-w, multiplied by digits after it.
    window_count: usize,
    /// Digits typed before a command; 0 is none.
    count: usize,
    /// A `g`, `d`, `Z`, `f` or the like waiting for its second key.
    key: Option<char>,
    /// An operator waiting for its motion, with the count typed
    /// before it; 0 is none, which `G` and `gg` tell from a typed 1.
    operator: Option<(Operator, usize)>,
    /// `"x` typed: the register the next operator or put uses.
    register: Option<char>,
    /// A motion is being run for an operator, not for the cursor.
    running: bool,
}

/// What `.` needs: the keys of the command under way and of the last
/// change.
#[derive(Debug, Default)]
struct Repeat {
    record: Vec<Key>,
    last: Vec<Key>,
    /// `.` is feeding keys back in.
    replaying: bool,
    /// A repeat's keys are at the queue's front and none of them has
    /// edited yet: the first that does pushes the undo cursor, as a
    /// typed change's first edit does. One stay's, cleared by
    /// `leave()`.
    first: bool,
}

/// A put waiting for the clipboard's text, and the number the reply
/// that answers it carries.
#[derive(Clone, Copy, Debug)]
struct Put {
    after: bool,
    count: usize,
    /// The selection it goes over, if any.
    over: Option<Visual>,
    continuation: u64,
}

/// Operation state retained while the minibuffer owns the editable line.
#[derive(Debug, Default)]
struct Prompt {
    at: char,
    before: Mode,
    text: String,
}

impl Prompt {
    fn text(&self) -> &str {
        &self.text
    }
}

/// The cursor, the column it wanted, and the `a`-`z` marks as they
/// stood before one change, for undo to extend the current marks
/// with, as nvim's `uh_namedm` does; redo is `marked` alone.
#[derive(Debug)]
struct Change {
    cursor: (usize, usize),
    want: usize,
    marks: Vec<(char, Pos)>,
}

/// Where the cursor and the marks were before each change, for undo
/// to put them back as nvim does, and how many of those changes stand
/// undone.
#[derive(Debug, Default)]
struct Undone {
    before: Vec<Change>,
    count: usize,
    /// An undo (`false`) or redo (`true`) is waiting for its reload.
    /// Never outlives one key, so the Buffer state carries it.
    walking: Option<bool>,
    /// The column the key now under way wanted when it began, which
    /// what it runs may have moved on before the snapshot is taken:
    /// an ex `:d` sets a want of its own where it leaves the cursor,
    /// and a `:g` one per marked line, where nvim's own `curswant`
    /// is recomputed by no ex line at all. Read by [`Vim::snapshot`]
    /// alone, and no longer than the key, so the Buffer state carries it with
    /// `walking`.
    want: usize,
    /// The line a change records its cursor on, at that line's
    /// column 0, where the key itself stood somewhere else: nvim's
    /// `do_sub` moves the cursor to the line it is substituting
    /// before it saves the change, so `u` after a `:s` lands there.
    /// Taken by [`Vim::changing`] at the next change, snapshot or
    /// not, so it never reaches a later one.
    saved: Option<usize>,
}

/// One window's remembered view of a Buffer.
#[derive(Clone, Debug, Default)]
struct Place {
    cursor: Pos,
    top: usize,
    options: reovim_client_api::chrome::view_options::Values,
    folds: folds::State,
}

#[derive(Clone, Debug, Default)]
struct WindowState {
    /// Inactive positions use line/column through multi-edit batches.
    position: Pos,
    anchor: usize,
    to_end: bool,
    block: Option<BlockInsert>,
    buffer: Option<Rd>,
    source: Option<Rd>,
    cursor: usize,
    top: usize,
    row_top: Option<usize>,
    scroll: usize,
    view_options: reovim_client_api::chrome::view_options::Values,
    wrapping: options::Wrapping,
    left: Option<Rd>,
    alt: Option<Rd>,
    want: usize,
    rows: usize,
    columns: usize,
    jumps: Jumps,
    remembered: BTreeMap<Rd, Place>,
    folds: folds::State,
}

#[derive(Debug, Default)]
struct BufferState {
    text: String,
    paging: Option<Paging>,
    lossy: bool,
    undone: Undone,
    last_visual: Option<Selection>,
    marks: Marks,
}

/// One Vim session and its active window/Buffer working state.
/// Inactive contexts retain their owned state by Resource identity.
// The bell, insert joining, wanted column and visual end are independent
// state flags; combining them into an enum would invent invalid coupling.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
pub struct Vim {
    macros: macros::Macros,
    bell: bool,
    // One stay.
    global: global::Global,
    mode: Mode,
    replacing: replace::Replacing,
    pending: Pending,
    scripted: bool,
    pairing: bool,
    resolving: Option<Key>,
    /// The keys a binding may still be, and the keys a failed prefix
    /// let go for the host's queue to run again.
    held: Held,
    /// What the last outcome that waited was numbered, and so what
    /// the next one takes: one counting for every wait there is — the
    /// clipboard's, and a search's own `epoch` — so a reply of an
    /// older number is stale wherever it came from and there is no
    /// second numbering to keep in step. 0 is no wait at all.
    ///
    /// It only ever grows, and it is the engine's for its whole life
    /// rather than a stay's: `leave` leaves it alone, so a reply the
    /// stay before it asked for cannot answer a wait of this one.
    continuation: u64,
    /// The input now running, whose a released key reads as its
    /// maker's: every key the engine keeps or asks for carries this
    /// press, so no clock and no source is ever invented.
    taken: Option<Input>,
    /// What Vim has read of one view's `matches`, and the motion
    /// waiting on it.
    found: Found,
    row_wait: Option<rows::Waiting>,
    row_answer: Option<reovim_client_api::chrome::rows::Position>,
    row_want: Option<u64>,
    tree_wait: Option<tree::Waiting>,
    tree_answer: tree::Answer,
    tree_selected: Option<(usize, usize)>,
    /// The `/` or `?` line's preview, while one of the two is open:
    /// the origin every way out goes back to, and the entry shown.
    preview: Option<search::Preview>,
    /// The next insert edit joins the revision under way.
    joining: bool,
    /// The last key kept `want` rather than setting it.
    keep_want: bool,
    /// Bytes of indent `o`, `O` or Enter just copied, dropped again if
    /// nothing is typed on the line.
    indent: usize,
    /// Text for the clipboard, until the tui takes it.
    clipboard: Option<String>,
    yank: Option<Vec<(usize, usize)>>,
    put: Option<Put>,
    /// What Tab last found on the `:` line; any other key drops it.
    /// Shown until the next key.
    message: String,
    message_seq: u64,
    message_level: u8,
    /// `at` and `before`, and what stands on the two lines, reset;
    /// their histories are kept.
    prompt: Prompt,

    // Kept.
    /// The bindings and the leader, which no swap of the region
    /// touches: a binding an `init` made outlives every Buffer.
    keymap: Keymap,
    float_output: bool,
    explorer_place: Option<&'static str>,
    /// The unnamed register, `None` until something fills it; an
    /// empty yank fills it, an empty delete does not.
    register: Option<Register>,
    /// `"a` to `"z`.
    registers: BTreeMap<char, Register>,
    /// What the clipboard last gave, for `.` to put again.
    last_clip: Register,
    /// The last `f`, `t`, `F` or `T`, for `;` and `,`.
    find: Option<(Find, char)>,
    /// `.record` is reset by `left`; `.last` is kept.
    repeat: Repeat,
    search: Search,
    /// Inactive Buffer working state, shared by every window over it.
    buffers: BTreeMap<Rd, BufferState>,
    /// `A`-`Z`, by source: not one Buffer's, and not moved by an edit
    /// in a Buffer that is not the one they name.
    files: BTreeMap<char, (Rd, Pos)>,
    /// A file mark or a jump list entry named by a Buffer that is not
    /// the loaded one: set by the Plugin once `Effect::Goto`'s ask has
    /// gone out, never by the engine itself, so a refused ask leaves
    /// nothing here to set. `start` takes it at its very own top,
    /// before the fallible work between the swap and its own
    /// `opened`, which is passed what was taken: a `start` that fails
    /// drops it with the local it became, rather than leaving it here
    /// for a later, unrelated `start` to find. Not `left`'s to reset:
    /// it must outlive the `leave` and `start` the swap runs between,
    /// which is what lets `leave` read its own `land`: `WALKED` is
    /// `<C-o>`'s and `<Tab>`'s own, exact like `EXACT` but not itself
    /// a jump, so `jump_to` sets neither `'` nor a list entry for it.
    arrive: Option<Goto>,
    window: WindowState,
    view_defaults: reovim_client_api::chrome::view_options::Values,
    buffer_state: BufferState,
    window_id: Option<Rd>,
    windows: BTreeMap<Rd, WindowState>,
}

/// The input of `key` in `origin`, taking `from`'s clock and source,
/// on its way in and let go by nothing yet.
///
/// Every key no person typed carries the press of the key that made
/// it — the `@a`, the `.`, or the prefix that let it go — so the host
/// invents no keyboard and a recorded stream replays as it was.
#[must_use]
pub fn keyed(key: Key, origin: u64, from: &Press) -> Input {
    let press = Press { key: key.code(), when: from.when, source: from.source };
    Input { press, origin, released: false }
}

/// The keys a macro or a `.` feeds, as the record carries them: the
/// codes a [`Press`] is read from, so the host makes its inputs
/// without reading a `Key` of its own.
fn coded(keys: &[Key]) -> Vec<u64> {
    keys.iter().map(|key| key.code()).collect()
}

/// One key of `origin`, for the tests inside this crate: a press of
/// no clock and no source, which the engine keeps and never reads.
#[cfg(test)]
pub(crate) fn tapped(key: Key, origin: u64) -> Input {
    keyed(key, origin, &Press { key: 0, when: 0, source: NONE })
}

fn selection_locator(col: bool, kind: Visual, lo: Pos, hi: Pos) -> String {
    if !col || kind == Visual::Line {
        return line_locator(lo.line, hi.line);
    }
    alloc::format!(
        "{}:{}-{}:{}",
        lo.line + 1,
        lo.column + 1,
        hi.line + 1,
        hi.column + 1
    )
}

fn line_locator(from: usize, to: usize) -> String {
    if from == to {
        alloc::format!("{}", from + 1)
    } else {
        alloc::format!("{}-{}", from + 1, to + 1)
    }
}

/// The key a press names, or none for a code no `Key` stands for:
/// the engine's one reading of a code, at its entry and of the keys
/// it kept from one.
fn key_of(press: &Press) -> Option<Key> {
    Key::of(press.key)
}

impl Vim {
    #[must_use]
    pub fn text(&self) -> &str {
        &self.buffer_state.text
    }

    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// The unnamed register, `None` while nothing has been yanked
    /// or deleted into it.
    #[must_use]
    pub const fn register(&self) -> Option<&Register> {
        self.register.as_ref()
    }

    /// What showcmd shows, which `/self/vim/pending` reads: the
    /// register, the operator's count where it is more than one, the
    /// operator's key, the count typed after it, and the key waiting
    /// for its second. Empty once the command has fired.
    #[must_use]
    pub fn showcmd(&self) -> String {
        let Pending { count, key, operator, register, .. } = &self.pending;
        let named = register.map(|name| alloc::format!("\"{name}"));
        let twice = operator.filter(|(_, n)| *n > 1);
        let after = (*count > 0).then(|| alloc::format!("{count}"));
        let mut out = named.unwrap_or_default();
        out.extend(twice.map(|(_, n)| alloc::format!("{n}")));
        out.extend(operator.map(|(op, _)| op.key()));
        out.extend(after);
        out.extend(*key);
        out
    }

    /// What register `name` holds, `"` being the unnamed one, with the
    /// newline a linewise one ends in, which is what the clipboard is
    /// handed: the kind is in the bytes as Vim treats it. Empty for a
    /// register nothing has been put in.
    #[must_use]
    pub fn stored(&self, name: char) -> String {
        let held = if name == '"' {
            self.register.as_ref()
        } else {
            self.registers.get(&name)
        };
        let Some(held) = held else { return String::new() };
        let end = if held.kind == Kind::Line { "\n" } else { "" };
        alloc::format!("{}{end}", held.text)
    }

    /// Text a `"+` or `"*` yank left for the clipboard, once.
    pub const fn clipped(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// After an undo or redo, as nvim places it: on the first changed
    /// line (`top`), at the column the cursor had before that change
    /// when this was its line, one line up for a change made by `o`
    /// (nvim's own test, the cursor sitting one line below the one
    /// the change was made from), else at a wanted column.
    ///
    /// `lines` is how many lines the text had before this undo or
    /// redo, which says both of the above. nvim recomputes
    /// `curswant` lazily, so a change of whole lines — an ex `:d`, a
    /// `:g/…/d`, `dd` — leaves standing the column the cursor wanted
    /// when the change was made, and the undo lands there whatever
    /// line it lands on; a change within its own lines has had that
    /// column recomputed since (`:s` sets its own where it leaves the
    /// cursor), and the column now wanted is nvim's. A redo of lines
    /// lands at the column the undo before it left, `curswant` having
    /// been set by that undo's own landing.
    ///
    /// The `o` rule is for an undo that takes lines away, never one
    /// that puts them back: `jl:3,5d` undone lands on line 3, though
    /// its top line is one below the cursor's just as an `o`'s is.
    ///
    /// An undo also extends the current marks with the `a`-`z` ones
    /// that change's `Change` kept, wiping nothing set since (nvim's
    /// `uh_namedm`); a redo is `marked` alone, its own forward shift
    /// already applied. `[`, `]` and `.` are set as nvim sets them
    /// for either: `[` and `]` to `top` and `bottom`, `.` to `top` on
    /// an undo and to `bottom` on a redo.
    fn undone_cursor(
        &mut self,
        top: usize,
        bottom: usize,
        redo: bool,
        lines: usize,
    ) {
        let made = self.buffer_state.undone.before.len()
            - self.buffer_state.undone.count;
        let before = if redo {
            self.buffer_state.undone.count =
                self.buffer_state.undone.count.saturating_sub(1);
            self.buffer_state.undone.before.get(made)
        } else {
            self.buffer_state.undone.count =
                (self.buffer_state.undone.count + 1).min(made.max(1));
            made.checked_sub(1)
                .and_then(|i| self.buffer_state.undone.before.get(i))
        };
        if !redo && let Some(change) = before {
            self.buffer_state.marks.local.extend(change.marks.iter().copied());
        }
        let now = self.line_count();
        let line = match before {
            Some(change)
                if now < lines && change.cursor.0 + 1 == top && top > 0 =>
            {
                change.cursor.0
            }
            _ => top,
        };
        let start = self
            .line_at(line)
            .unwrap_or_else(|| self.line_at(now - 1).unwrap_or(0));
        // The column a change of lines lands at: the one the change
        // was made with, and for a redo the one the undo before it
        // left, that undo's own landing having set it.
        let want = match before {
            Some(change) if !redo => change.want,
            _ => self.window.want,
        };
        self.window.cursor = match before {
            Some(_) if now != lines => self.at_screen_column(start, want),
            Some(change) if change.cursor.0 == line => {
                self.at_column(start, change.cursor.1)
            }
            _ => self.at_screen_column(start, self.window.want),
        };
        self.window.want = self.wanted();
        self.buffer_state.marks.local.insert('[', Pos { line: top, column: 0 });
        self.buffer_state
            .marks
            .local
            .insert(']', Pos { line: bottom, column: 0 });
        let dot = if redo { bottom } else { top };
        self.buffer_state.marks.local.insert('.', Pos { line: dot, column: 0 });
    }

    /// `[`, from the lowest edit start of `edits`, and `]`, from the
    /// highest edit end, each carried through the edits after it into
    /// final coordinates (`carried`); `None` for no edits at all,
    /// `.min()`'s and `.max()`'s own `?` on an empty `edits`.
    ///
    /// `typed` (insert mode's own edits, `changing`'s caller says)
    /// leaves `]` where the typing itself left the cursor, one past
    /// the last byte put in, nvim's own rule for `Insstart`; untyped
    /// (a put among them, `len == 0` on every edit just as typing is)
    /// leaves `]` on the last byte actually put in, the general case
    /// `last_char_before` reads, as does one that took bytes too
    /// (`:s`, `J`, a delete).
    fn batch_span(&self, edits: &[Edit], typed: bool) -> Option<(Pos, Pos)> {
        let start = |i: usize| counted(edits[i].at);
        let open = (0..edits.len())
            .map(|i| carried(start(i), &edits[i + 1..]))
            .min()?;
        let close_end = (0..edits.len())
            .map(|i| carried(start(i) + edits[i].text.len(), &edits[i + 1..]))
            .max()?;
        let close = if typed {
            close_end
        } else {
            self.last_char_before(close_end, open)
        };
        Some((self.pos_at(open), self.pos_at(close)))
    }

    /// A change is being made: the cursor kept for undo, with the
    /// `a`-`z` marks as they stood; what stood undone is forgotten,
    /// as a new change ends redo. Every edit the effect made moves
    /// the marks in order, [`Self::marked`] being the one door, a
    /// repeat's keys included: they come through the queue once, and
    /// there is no second pass over them.
    /// `typed` is whether the mode this key (or `pasted`, `did`) found
    /// Vim in was Insert, before the key itself may have left it: a
    /// block insert's Esc is still typed on its way out; a `c` that
    /// enters Insert as part of the same key is not, on its way in.
    fn changing(
        &mut self,
        before: (usize, usize),
        effect: &mut Effect,
        typed: bool,
    ) {
        if matches!(effect, Effect::Undo | Effect::Redo) {
            self.macros.joined = false;
        }
        match effect {
            Effect::Undo => {
                return self.buffer_state.undone.walking = Some(false);
            }
            Effect::Redo => {
                return self.buffer_state.undone.walking = Some(true);
            }
            _ => {}
        }
        let own = effect_edits(effect).first().is_some_and(|e| !e.join);
        self.continued(effect);
        let edits = effect_edits(effect);
        let starting = edits.first().is_some_and(|e| !e.join);
        // A repeat's keys come through the queue, so there is no
        // outer pass to take the snapshot: its own first edit takes
        // it, exactly as a typed change's first edit does.
        let first =
            !edits.is_empty() && core::mem::take(&mut self.repeat.first);
        let saved = self.buffer_state.undone.saved.take().map(|line| (line, 0));
        if starting && (!self.repeat.replaying || first) {
            self.snapshot(saved.unwrap_or(before));
        }
        for edit in edits {
            self.marked(edit);
        }
        self.mark_batch(edits, own, typed);
    }

    /// The undo snapshot a revision's own first edit takes: the
    /// cursor before it and the column it wanted, with the `a`-`z`
    /// marks as they stood. `before` is the change's own cursor
    /// where it kept one (`Undone::saved`), the key's own else.
    fn snapshot(&mut self, before: (usize, usize)) {
        let made = self.buffer_state.undone.before.len()
            - self.buffer_state.undone.count;
        self.buffer_state.undone.before.truncate(made);
        let marks = self
            .buffer_state
            .marks
            .local
            .range('a'..='z')
            .map(|(&c, &p)| (c, p));
        self.buffer_state.undone.before.push(Change {
            cursor: before,
            want: self.buffer_state.undone.want,
            marks: marks.collect(),
        });
        self.buffer_state.undone.count = 0;
    }

    /// `[`, `]` and `.` after `edits`: `batch_span` reads the text
    /// now held, which is every edit of this effect already applied;
    /// `carried` maps each edit's own start and end through the edits
    /// after it into that final state. `[` and `.` are the
    /// revision's own start, set once and never moved by an edit that
    /// joins it (a session's second keystroke and on); `]` is the
    /// revision's own end so far, and every edit of it, joining or
    /// not, reaches that far.
    fn mark_batch(&mut self, edits: &[Edit], starting: bool, typed: bool) {
        let Some((open, close)) = self.batch_span(edits, typed) else { return };
        if starting {
            self.buffer_state.marks.local.insert('[', open);
            self.buffer_state.marks.local.insert('.', open);
        }
        self.buffer_state.marks.local.insert(']', close);
    }

    /// The one door every edit reaches positions through: the local
    /// marks, and of this source the file marks, moved past `edit`.
    /// `loaded`'s own synthetic edit goes through it too, before
    /// `undone_cursor`, and stops there: a reload is not a change,
    /// and sets no `[`, `]` or `.`.
    fn marked(&mut self, edit: &Edit) {
        // The one door positions move through is the one door the
        // list is dropped at: it is never patched, and the fill
        // begins again for whoever asks next, under a number of its
        // own drawn from the one counting, so a read of the list this
        // edit dropped answers nothing.
        self.found.epoch = self.continuing();
        self.found.key = None;
        self.found.after.clear();
        self.found.before.clear();
        self.found.filled = Filled::More;
        self.found.shown = None;
        // An edit from anywhere ends a wait, and here alone: the list
        // the motion waited on is gone, so there is nothing left to
        // run it again on. Unconditional, this would put `pending`
        // back at every edit, and a record left would hold `d/b<CR>`
        // before the next change's own keys.
        self.tree_selected = None;
        self.window.row_top = None;
        self.row_want = None;
        if self.found.waiting.take().is_some()
            || self.tree_wait.take().is_some()
            || self.row_wait.take().is_some()
        {
            self.pending = Pending::default();
            self.repeat.record.clear();
        }
        if self.is_paged() {
            // Fixed-row replacements preserve retained global byte anchors.
            self.buffer_state.marks.index(&self.buffer_state.text);
            return;
        }
        self.move_windows(edit);
        self.window.folds.edited(
            &self.buffer_state.text,
            edit,
            &self.window.view_options,
        );
        let source = self.window.source;
        self.buffer_state.marks.moved(
            edit,
            &mut self.files,
            &mut self.window.jumps.list,
            source,
            &mut self.global.lines,
        );
    }

    /// The last real char before byte `end` of the text now held, a
    /// trailing `\n` skipped first, `prev_char` reading the char
    /// boundaries of the text so a wide char never splits, never
    /// before `floor`.
    pub(crate) fn last_char_before(&self, end: usize, floor: usize) -> usize {
        let before_nl =
            end - usize::from(self.buffer_state.text[..end].ends_with('\n'));
        if before_nl <= floor { floor } else { self.prev_char(before_nl) }
    }

    /// `at` as a [`Pos`]: the line it is on, and its column, in
    /// bytes from that line's own start, as nvim's `col` reads.
    pub(crate) fn pos_at(&self, at: usize) -> Pos {
        let line = self.buffer_state.paging.map_or_else(
            || self.buffer_state.text[..at].matches('\n').count(),
            |page| page.first + at / page.stride,
        );
        Pos { line, column: at - self.line_start(at) }
    }

    /// A [`Pos`] as a byte of the text now held, its line clamped to
    /// one the text still has, its column floored to a char boundary
    /// the text still has one at or before. A column of `usize::MAX`
    /// is nvim's MAXCOL, a line's end however long it has grown.
    pub(crate) fn byte_at(&self, pos: Pos) -> usize {
        let line = pos.line.min(self.line_count() - 1);
        let start = self.line_at(line).unwrap_or(0);
        let mut at = start.saturating_add(pos.column).min(self.line_end(start));
        while !self.buffer_state.text.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    /// The cursor's line and column, in chars from 0.
    #[must_use]
    pub fn position(&self) -> (usize, usize) {
        self.position_of(self.window.cursor)
    }

    /// A digit onto the count: `0` only after another, being a motion
    /// else.
    const fn digit(&mut self, key: Key) -> bool {
        if matches!(self.pending.key, Some(key) if key != '\u{17}') {
            return false;
        }
        let Key::Char(digit @ '0'..='9') = key else { return false };
        if digit == '0' && self.pending.count == 0 {
            return false;
        }
        let digit = digit as usize - '0' as usize;
        self.pending.count =
            self.pending.count.saturating_mul(10).saturating_add(digit);
        self.keep_want = true;
        true
    }

    fn normal(&mut self, key: Key) -> Effect {
        if self.digit(key) {
            return Effect::Nothing;
        }
        let count = core::mem::take(&mut self.pending.count);
        let n = count.max(1);
        if let Some(first) = self.pending.key.take() {
            return self.second(first, key, count);
        }
        if let Some((op, first)) = self.pending.operator
            && key == Key::Char(op.key())
        {
            self.pending.operator = None;
            return self.lines(op, first.max(1).saturating_mul(n));
        }
        if let Some(motion) = Motion::of(key, count) {
            return self.motion(motion, n);
        }
        if let Some(first) = self.opens(key) {
            return self.wait(first, count);
        }
        let effect = match key {
            Key::Ctrl('w') if self.pending.operator.is_none() => {
                return self.window_prefix(count);
            }
            Key::Char('d') => return self.operator(Operator::Delete, count),
            Key::Char('c') => return self.operator(Operator::Change, count),
            Key::Char('y') => return self.operator(Operator::Yank, count),
            Key::Char('>') => {
                return self.operator(Operator::ShiftRight, count);
            }
            Key::Char('<') => return self.operator(Operator::ShiftLeft, count),
            Key::Char(c @ ('/' | '?')) => return self.prompt(c, count),
            _ if self.pending.operator.take().is_some() => Effect::Nothing,
            Key::Char('q') if self.macros.fed => Effect::Nothing,
            Key::Ctrl('^' | '6') => Effect::Switch(Switch::Alternate),
            Key::Char('q') if self.macros.recording.is_some() => {
                return self.recorded();
            }
            Key::Char(first @ ('q' | '@')) => return self.wait(first, count),
            Key::Ctrl(c @ ('f' | 'b' | 'd' | 'u' | 'e' | 'y')) => {
                return self.scroll_command(c, count);
            }
            Key::Ctrl('o') => return self.jumped(true, n),
            Key::Tab => return self.jumped(false, n),
            Key::Char('~') => self.tilde(n),
            Key::Char('v') => self.enter_visual(Visual::Char),
            Key::Char('V') => self.enter_visual(Visual::Line),
            Key::Ctrl('v') => self.enter_visual(Visual::Block),
            Key::Char('i') => self.enter_insert(),
            Key::Char('R') => self.enter_replace(n),
            Key::Char('a') => {
                self.window.cursor = self.append_at();
                self.enter_insert()
            }
            Key::Char('I') => {
                self.window.cursor = self.first_non_blank(self.window.cursor);
                self.enter_insert()
            }
            Key::Char('A') => {
                self.window.cursor = self.line_end(self.window.cursor);
                self.enter_insert()
            }
            Key::Char('o') => {
                let indent = self.indent_of(self.window.cursor);
                self.window.cursor = self.line_end(self.window.cursor);
                self.enter_insert();
                self.open_line(&indent)
            }
            Key::Char('O') => {
                let indent = self.indent_of(self.window.cursor);
                self.window.cursor = self.line_start(self.window.cursor);
                self.enter_insert();
                let effect = self.put_str(&alloc::format!("{indent}\n"));
                self.window.cursor -= 1;
                self.indent = indent.len();
                effect
            }
            Key::Char('x') => self.operate(Operator::Delete, n, Motion::Right),
            Key::Char('X') => self.operate(Operator::Delete, n, Motion::Left),
            Key::Char('D') => {
                self.operate(Operator::Delete, n, Motion::LineEnd)
            }
            Key::Char('C') => {
                self.operate(Operator::Change, n, Motion::LineEnd)
            }
            // nvim maps `Y` to `y$`.
            Key::Char('Y') => self.operate(Operator::Yank, n, Motion::LineEnd),
            Key::Char('p') => self.paste(true, n),
            Key::Char('P') => self.paste(false, n),
            Key::Char('J') => self.join(n),
            Key::Char('.') => return self.replay(count),
            Key::Char('u') => Effect::Undo,
            Key::Ctrl('r') => Effect::Redo,
            Key::Char(':') => self.prompt(':', count),
            _ => Effect::Nothing,
        };
        self.settle(&effect);
        effect
    }

    /// The first key of a pair, if `key` is one: `g`, a find, a
    /// register, a mark, and `Z` and `r`, which no operator may be
    /// waiting on — `dZ` and `dr` abort the operator as nvim has
    /// them — against an object's `i` or `a`, which only an operator
    /// takes. `q` and `@` are not here: an operator swallows them
    /// first, which their own arms in [`Self::normal`] read.
    const fn opens(&self, key: Key) -> Option<char> {
        let Key::Char(c) = key else { return None };
        let operator = self.pending.operator.is_some();
        match c {
            'g' | 'f' | 't' | 'F' | 'T' | '"' | '\'' | '`' | 'm' => Some(c),
            'i' | 'a' if operator => Some(c),
            'Z' | 'r' | 'z' | ']' | '[' if !operator => Some(c),
            _ => None,
        }
    }

    /// The second key of a pair: `gg`, `dd`, `ZZ`, `fx` and the like.
    fn second(&mut self, first: char, key: Key, count: usize) -> Effect {
        if first == '\u{17}' {
            return self.window_second(key, count);
        }
        let n = count.max(1);
        if let Some(motion) = self.pair(first, key, count) {
            return self.motion(motion, n);
        }
        match (first, key) {
            (
                'z',
                Key::Char(c @ ('c' | 'o' | 'a' | 'R' | 'M' | 'j' | 'k' | 'v')),
            ) => self.fold_control(c, n),
            ('z', Key::Char(c @ ('l' | 'h' | 's' | 'e'))) => {
                self.side_command(c, count)
            }
            ('z', Key::Char(c @ ('t' | 'z' | 'b'))) => {
                self.align_command(c, count)
            }
            (']', Key::Char('h')) => {
                self.ex(&alloc::format!("GitNextHunk {n}"))
            }
            ('[', Key::Char('h')) => {
                self.ex(&alloc::format!("GitPreviousHunk {n}"))
            }
            ('g', Key::Char('u')) => self.operator(Operator::Lower, count),
            ('g', Key::Char('U')) => self.operator(Operator::Upper, count),
            ('g', Key::Char('~')) => self.operator(Operator::Toggle, count),
            ('g', Key::Char('v')) => self.reselect(),
            ('g', Key::Char('F')) => Effect::FileAtCursor,
            ('g', Key::Char('d')) => Effect::GoToPosition,
            ('g', Key::Char('t' | 'T')) => {
                self.pending.operator = None;
                self.repeat.record.clear();
                Effect::Tab(tab_command::TabCommand::Cycle {
                    backward: key == Key::Char('T'),
                    count,
                })
            }
            ('"', Key::Char(name)) => self.named(name, count),
            ('m', Key::Char(name @ ('a'..='z' | 'A'..='Z'))) => {
                self.repeat.record.clear();
                self.set_mark(name)
            }
            ('q', Key::Char(name @ ('a'..='z' | 'A'..='Z'))) => {
                self.record_into(name)
            }
            ('@', Key::Char(name @ ('a'..='z' | 'A'..='Z' | '@' | ':'))) => {
                self.macro_run(name, n)
            }
            ('r', key) => {
                let effect = self.replaced(key, n);
                self.settle(&effect);
                effect
            }
            ('Z', Key::Char('Z')) => Effect::Quit(Quit::Write),
            ('Z', Key::Char('Q')) => Effect::Quit(Quit::Force),
            _ => {
                self.pending.operator = None;
                self.repeat.record.clear();
                Effect::Nothing
            }
        }
    }

    /// The motion a pair names, in normal and visual mode alike:
    /// `gg`, an object after `i` or `a`, or a find, which `;` and `,`
    /// then repeat.
    pub(crate) const fn pair(
        &mut self,
        first: char,
        key: Key,
        count: usize,
    ) -> Option<Motion> {
        let Key::Char(c) = key else { return None };
        let motion = match first {
            'g' if c == 'e' => Motion::WordEndBack { big: false },
            'g' if c == 'E' => Motion::WordEndBack { big: true },
            'g' if c == 'j' => Motion::ScreenDown,
            'g' if c == 'k' => Motion::ScreenUp,
            'g' if c == 'g' => Motion::Line(count.saturating_sub(1)),
            'i' | 'a' => Motion::Object { inner: first == 'i', kind: c },
            'f' => Motion::Find(Find::Forward, c),
            't' => Motion::Find(Find::ForwardTo, c),
            'F' => Motion::Find(Find::Backward, c),
            'T' => Motion::Find(Find::BackwardTo, c),
            '\'' => Motion::Mark { name: c, exact: false },
            '`' => Motion::Mark { name: c, exact: true },
            _ => return None,
        };
        if let Motion::Find(kind, c) = motion {
            self.find = Some((kind, c));
        }
        Some(motion)
    }

    /// `"x`: the register `name` for what comes next; the count waits.
    pub(crate) const fn named(&mut self, name: char, count: usize) -> Effect {
        self.pending.register = Some(name);
        self.pending.count = count;
        self.keep_want = true;
        Effect::Nothing
    }

    /// The clipboard's `text` put: lines of its own when it ends in a
    /// newline, as nvim reads it.
    fn put_text(&mut self, text: &str, put: Put) -> Effect {
        let kind = if text.ends_with('\n') { Kind::Line } else { Kind::Char };
        let text = String::from(text.strip_suffix('\n').unwrap_or(text));
        let register = Register { text, kind };
        self.last_clip = register.clone();
        match put.over {
            Some(kind) => self.paste_over(kind, register),
            None => self.paste_register(register, put.after, put.count),
        }
    }

    /// `first` waits for its second key; the count waits with it.
    const fn wait(&mut self, first: char, count: usize) -> Effect {
        self.pending.key = Some(first);
        self.pending.count = count;
        self.keep_want = true;
        Effect::Nothing
    }

    /// `{n}r{key}`: `n` chars from the cursor become `key`'s char,
    /// one of whatever width replacing one of whatever width, the
    /// cursor left on the last of them; `<CR>` replaces the whole
    /// count with one line break, and `<Esc>` — or any key that is
    /// no char to put — cancels.
    ///
    /// Fewer than `n` chars left on the line and nothing happens at
    /// all, as nvim's `nv_replace` has it: the cursor does not move
    /// and no revision is made.
    fn replaced(&mut self, key: Key, n: usize) -> Effect {
        let c = match key {
            Key::Char(c) => c,
            Key::Enter => '\n',
            _ => return Effect::Nothing,
        };
        let at = self.window.cursor;
        let end = self.line_end(at);
        if self.buffer_state.text[at..end].chars().count() < n {
            self.ring();
            return Effect::Nothing;
        }
        let len: usize = self.buffer_state.text[at..end]
            .chars()
            .take(n)
            .map(char::len_utf8)
            .sum();
        let (text, last) = if c == '\n' {
            // One break for the whole count, the cursor on the line
            // it opened.
            (String::from(c), 1)
        } else {
            // One char for each, the cursor on the last of them.
            (core::iter::repeat_n(c, n).collect(), (n - 1) * c.len_utf8())
        };
        let effect = self.replace(at, len, text);
        self.window.cursor = at + last;
        self.clamp();
        effect
    }

    /// An operator key, `count` the digits typed before it and 0
    /// none of them: the operator waits for a motion, or doubled
    /// (`dd`, `cc`, `yy`, `gUgU`) takes that many lines.
    fn operator(&mut self, op: Operator, count: usize) -> Effect {
        match self.pending.operator.take() {
            Some((waiting, before)) if waiting == op => {
                self.lines(op, before.max(1).saturating_mul(count.max(1)))
            }
            Some(_) => {
                self.repeat.record.clear();
                Effect::Nothing
            }
            None => {
                self.pending.operator = Some((op, count));
                self.keep_want = true;
                Effect::Nothing
            }
        }
    }

    /// `op` over `n` whole lines from the cursor's.
    fn lines(&mut self, op: Operator, n: usize) -> Effect {
        let effect = self.operate(op, n, Motion::Lines);
        self.settle(&effect);
        effect
    }

    /// `motion` `n` times for the cursor, or for the operator waiting.
    ///
    /// A search the list cannot answer leaves from here, before
    /// anything is taken: `pending` stands through the wait, so the
    /// operator is still the operator when the motion runs again.
    fn motion(&mut self, motion: Motion, n: usize) -> Effect {
        if let Some(effect) = self.row_wanting(motion, n) {
            return effect;
        }
        if !matches!(motion, Motion::ScreenDown | Motion::ScreenUp) {
            self.row_want = None;
        }
        if let Motion::Object { inner, kind } = motion
            && let Some(effect) = self.tree_wanting(inner, kind, n, false)
        {
            return effect;
        }
        if let Some(effect) = self.wanting(motion, n) {
            return effect;
        }
        let effect = match self.pending.operator.take() {
            Some((op, before)) => {
                let n = before.max(1).saturating_mul(n);
                // nvim's `normal_cmd` multiplies the count typed
                // before the operator into the one typed after it,
                // and for `G` and `gg` that count is a line number,
                // not a repetition: the product is the line. Without
                // one before it the motion already holds the line its
                // own count named, or the last or the first with no
                // count at all; a typed 1 counts like any digit.
                let motion = match motion {
                    Motion::Line(_) if before > 0 => Motion::Line(n - 1),
                    motion => motion,
                };
                self.operate(op, n, motion)
            }
            None => self.move_by(motion, n),
        };
        self.settle(&effect);
        effect
    }

    /// The command is over: a change is what `.` repeats, anything
    /// else is forgotten. An insert goes on recording until Esc.
    fn settle(&mut self, effect: &Effect) {
        if self.repeat.replaying
            || matches!(
                self.mode,
                Mode::Insert | Mode::Replace | Mode::Visual(_)
            )
        {
            return;
        }
        match effect {
            Effect::Edits(_) => {
                self.repeat.last = core::mem::take(&mut self.repeat.record);
            }
            Effect::Clipboard(_) => {}
            _ => self.repeat.record.clear(),
        }
    }

    /// `.`: the last change's keys for the queue to run, its count
    /// replaced by `count` when there is one.
    fn replay(&mut self, count: usize) -> Effect {
        self.repeat.record.clear();
        let mut keys: Vec<Key> = self.repeat.last.clone();
        if keys.is_empty() {
            return Effect::Nothing;
        }
        if count > 0 {
            let digits = keys.iter().take_while(|k| is_digit(**k)).count();
            keys.drain(..digits);
            let count = alloc::format!("{count}");
            keys.splice(0..0, count.chars().map(Key::Char));
        }
        self.repeat.first = true;
        Effect::Fed(Fed { keys: coded(&keys), repeat: true })
    }

    fn insert(&mut self, key: Key) -> Effect {
        let outcome = match key {
            Key::Char(c) => Outcome::Insert(u64::from(c)),
            Key::Enter => Outcome::Newline,
            Key::Tab => Outcome::Insert(u64::from('\t')),
            Key::Backspace => Outcome::Backspace,
            Key::Left => Outcome::Left,
            Key::Right => Outcome::Right,
            Key::Up => Outcome::Up,
            Key::Down => Outcome::Down,
            Key::Home => Outcome::Home,
            Key::End => Outcome::End,
            Key::Esc => Outcome::Leave,
            Key::Ctrl(_) | Key::Alt(_) | Key::ShiftEnter | Key::CtrlEnter => {
                Outcome::Nothing
            }
        };
        self.inserted(outcome)
    }

    /// Select declared insert resolution for subsequent keys.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.resolve_insert(true);
    /// ```
    pub const fn resolve_insert(&mut self, enabled: bool) {
        self.scripted = enabled;
        self.resolving = None;
    }

    /// Apply the answer to the most recent [`Effect::Resolve`].
    /// A consumed or abandoned request has no effect.
    ///
    /// ```
    /// use reovim_client_api::resolver::Outcome;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.resolved(Outcome::Left),
    ///     reovim_plugin_vim::Effect::Nothing);
    /// ```
    pub fn resolved(&mut self, outcome: Outcome) -> Effect {
        let Some(key) = self.resolving.take() else { return Effect::Nothing };
        self.acted_by(key, Some(outcome))
    }

    /// Enable the host's optional pairing provider for insert scalars.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.pairing(true);
    /// ```
    pub const fn pairing(&mut self, enabled: bool) {
        self.pairing = enabled;
    }

    /// Current UTF-8 insertion offset for the host's pair request.
    ///
    /// ```
    /// let vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.insertion_cursor(), 0);
    /// ```
    #[must_use]
    pub const fn insertion_cursor(&self) -> usize {
        self.window.cursor
    }

    /// Accept a scalar after the pair provider declined step-over.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.insert_at(0);
    /// vim.pair_scalar('(');
    /// assert_eq!(vim.text(), "(");
    /// ```
    pub fn pair_scalar(&mut self, scalar: char) -> Effect {
        let before = self.position_of(self.inside(self.window.cursor));
        let effect = self.put(scalar);
        self.around(before, true, effect)
    }

    /// Apply a checked pair suffix within the current insert revision.
    /// Invalid spans or cursor positions leave the draft unchanged.
    ///
    /// # Errors
    /// `Invalid` for a non-Insert mode, invalid span or insertion cursor.
    ///
    /// ```
    /// use reovim_client_api::pairs::PairDecision;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.insert_at(0);
    /// vim.pair_scalar('(');
    /// let reply = PairDecision { generation: 0, active: true,
    ///     handled: true, edit: true,
    ///     at: 1, len: 0, text: ")".into(), cursor: 1 };
    /// vim.pair_decision(reply).unwrap();
    /// assert_eq!(vim.text(), "()");
    /// ```
    pub fn pair_decision(
        &mut self,
        reply: reovim_client_api::pairs::PairDecision,
    ) -> Result<Effect, reovim_kernel_interface::Error> {
        use reovim_kernel_interface::Error;
        let at = usize::try_from(reply.at).map_err(|_| Error::Invalid)?;
        let len = usize::try_from(reply.len).map_err(|_| Error::Invalid)?;
        let cursor =
            usize::try_from(reply.cursor).map_err(|_| Error::Invalid)?;
        let end = at.checked_add(len).ok_or(Error::Invalid)?;
        if self.mode != Mode::Insert
            || !self.buffer_state.text.is_char_boundary(at)
            || !self.buffer_state.text.is_char_boundary(end)
        {
            return Err(Error::Invalid);
        }
        let mut next = self.buffer_state.text.clone();
        if reply.edit {
            next.replace_range(at..end, &reply.text);
        }
        if !next.is_char_boundary(cursor) {
            return Err(Error::Invalid);
        }
        let before = self.position_of(self.inside(self.window.cursor));
        let effect = if reply.edit {
            self.edit(at, len, reply.text)
        } else {
            Effect::Moved
        };
        self.window.cursor = cursor;
        self.window.want = self.wanted();
        Ok(self.around(before, true, effect))
    }

    fn inserted(&mut self, outcome: Outcome) -> Effect {
        match outcome {
            Outcome::Nothing | Outcome::Release(_) => Effect::Nothing,
            Outcome::Insert(scalar)
                if self.pairing && self.mode == Mode::Insert =>
            {
                u32::try_from(scalar)
                    .ok()
                    .and_then(char::from_u32)
                    .map_or(Effect::Nothing, Effect::Pair)
            }
            Outcome::Insert(scalar) => u32::try_from(scalar)
                .ok()
                .and_then(char::from_u32)
                .map_or(Effect::Nothing, |c| self.typing(c)),
            Outcome::Newline => {
                self.open_line(&self.indent_of(self.window.cursor))
            }
            Outcome::Backspace if self.mode == Mode::Replace => {
                self.replace_backspace()
            }
            Outcome::Backspace => self.backspace(),
            Outcome::Left => self.arrow(Self::left),
            Outcome::Right => self.arrow(Self::right),
            Outcome::Up => self.arrow(|v| v.vertical(false)),
            Outcome::Down => self.arrow(|v| v.vertical(true)),
            Outcome::Home => {
                self.arrow(|v| v.go(v.line_start(v.window.cursor)))
            }
            Outcome::End => self.arrow(|v| v.go(v.line_end(v.window.cursor))),
            Outcome::Leave if self.mode == Mode::Replace => {
                self.leave_replace()
            }
            Outcome::Leave => self.leave_insert(),
            Outcome::Replay(fed) => Effect::Fed(fed),
            Outcome::Run(command) => Effect::Command(command),
        }
    }

    fn release(&mut self, keys: &[u64]) {
        let Some(taken) = self.taken.clone() else { return };
        let keys: Option<Vec<Key>> =
            keys.iter().copied().map(Key::of).collect();
        let Some(keys) = keys else { return };
        self.held.released.extend(
            keys.into_iter().map(|key| keyed(key, taken.origin, &taken.press)),
        );
    }

    /// Esc: back to normal mode, the insert being the last change,
    /// a pending indent dropped, the cursor stepped back.
    fn leave_insert(&mut self) -> Effect {
        self.mode = Mode::Normal;
        if !self.repeat.replaying {
            self.repeat.last = core::mem::take(&mut self.repeat.record);
        }
        if let Some(block) = self.window.block.take() {
            let effect = self.finish_block(block);
            self.clamp();
            return effect;
        }
        let dropped = self.drop_indent();
        self.window.cursor = self.stepped_back();
        dropped.unwrap_or(Effect::Moved)
    }

    /// A new line after the cursor with `indent` copied onto it, as
    /// `autoindent` does; an indent still pending on the old line goes
    /// with the same edit, so that line is left empty.
    fn open_line(&mut self, indent: &str) -> Effect {
        let pending = core::mem::take(&mut self.indent);
        let at = self.window.cursor - pending;
        let text = alloc::format!("\n{indent}");
        self.window.cursor = at + text.len();
        self.indent = indent.len();
        self.edit(at, pending, text)
    }

    /// The indent nothing was typed after, removed; the cursor at
    /// the line's start.
    fn drop_indent(&mut self) -> Option<Effect> {
        let pending = core::mem::take(&mut self.indent);
        if pending == 0 {
            return None;
        }
        let at = self.window.cursor - pending;
        self.window.cursor = at;
        Some(self.edit(at, pending, String::new()))
    }

    /// Insert mode at the cursor; the first edit starts a revision.
    const fn enter_insert(&mut self) -> Effect {
        self.mode = Mode::Insert;
        self.joining = false;
        Effect::Moved
    }

    /// A move inside an insert ends its undo step, as in Vim, and
    /// keeps whatever indent was copied.
    fn arrow(&mut self, motion: impl FnOnce(&mut Self) -> Effect) -> Effect {
        self.joining = false;
        self.indent = 0;
        let effect = motion(self);
        self.replace_moved();
        effect
    }

    fn typing(&mut self, c: char) -> Effect {
        if self.mode == Mode::Replace { self.overtyped(c) } else { self.put(c) }
    }

    /// `c` at the cursor.
    fn put(&mut self, c: char) -> Effect {
        self.indent = 0;
        self.put_str(&String::from(c))
    }

    /// `text` at the cursor.
    fn put_str(&mut self, text: &str) -> Effect {
        let at = self.window.cursor;
        self.window.cursor += text.len();
        self.edit(at, 0, String::from(text))
    }

    fn backspace(&mut self) -> Effect {
        self.indent = 0;
        let Some(c) =
            self.buffer_state.text[..self.window.cursor].chars().next_back()
        else {
            return Effect::Nothing;
        };
        self.window.cursor -= c.len_utf8();
        self.edit(self.window.cursor, c.len_utf8(), String::new())
    }

    /// `len` bytes at `at` become `text`, joined to the revision
    /// under way when an insert is.
    fn edit(&mut self, at: usize, len: usize, mut text: String) -> Effect {
        self.owed_eol(at, len, &mut text);
        self.buffer_state.text.replace_range(at..at + len, &text);
        let join = core::mem::replace(&mut self.joining, true);
        Effect::Edits(alloc::vec![edited(at, len, text, join)])
    }

    /// `text`, about to replace `at..at + len`, given the `\n` it
    /// owes: a final `\n` ends a line, so an edit that leaves a text
    /// which had none ending in one — `o` at that end, a `\r` of
    /// `:s` there, the last line's chars taken — has put the cursor
    /// on a line the text does not hold, and one `\n` more is that
    /// line, as nvim holds `["11", ""]`. The splices that can reach
    /// the end (`edit`, `:s`, a block's) pass here first.
    pub(crate) fn owed_eol(&self, at: usize, len: usize, text: &mut String) {
        let last = at + len == self.buffer_state.text.len()
            && !self.buffer_state.text.ends_with('\n');
        let tail = if text.is_empty() {
            &self.buffer_state.text[..at]
        } else {
            text.as_str()
        };
        let owed = last && tail.ends_with('\n');
        if owed {
            text.push('\n');
        }
    }

    /// Replace a UTF-8 byte range as a revision of its own.
    /// A host applies the returned edits to the Buffer through its usual
    /// effect path; [`Self::ran`] records a change made without a key.
    /// Invalid ranges leave text unchanged and return an error message.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"abc\n");
    /// vim.ran(|vim| vim.replace(1, 1, "X".into()));
    /// assert_eq!(vim.text(), "aXc\n");
    /// ```
    pub fn replace(&mut self, at: usize, len: usize, text: String) -> Effect {
        if !at.checked_add(len).is_some_and(|end| {
            self.buffer_state.text.is_char_boundary(at)
                && self.buffer_state.text.is_char_boundary(end)
        }) {
            return self.error("E: invalid Buffer edit");
        }
        self.joining = false;
        self.edit(at, len, text)
    }

    /// `len` bytes at `at` gone as a revision of their own. Nothing
    /// when there is nothing to remove.
    fn remove(&mut self, at: usize, len: usize) -> Effect {
        if len == 0 {
            return Effect::Nothing;
        }
        self.replace(at, len, String::new())
    }

    /// `motion` `n` times, or until one goes nowhere; `Moved` if any
    /// of them moved.
    fn repeat(
        &mut self,
        n: usize,
        mut motion: impl FnMut(&mut Self) -> Effect,
    ) -> Effect {
        let count =
            (0..n).take_while(|_| motion(self) == Effect::Moved).count();
        if n > 0 && count == 0 {
            self.ring();
        }
        moved(count > 0)
    }
}

/// The engine's own calls: what a key does, and what the Plugin at
/// the bottom of this file needs of it.
impl Vim {
    /// `bytes` as the text, lossily; the cursor stays where it can.
    /// True when the text differs from before.
    ///
    /// The difference from the text held before is one synthetic
    /// edit over the common prefix and suffix, which moves every
    /// position through `marked` before the cursor is placed: an
    /// undo, a redo, and the reload a stale flush or `:e`/`:e!` makes
    /// are each one of these, never a change of their own. The
    /// prefix and suffix are found over chars, never a byte that
    /// splits one, so the edit's own `at` is always a boundary.
    pub fn loaded(&mut self, bytes: &[u8]) -> bool {
        self.loaded_edit(bytes).is_some()
    }

    /// Load Buffer bytes and return the edit that moved retained positions.
    /// A host can carry its own ranges through undo, redo and reload using
    /// this same UTF-8 edit. Unchanged bytes return None.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"abc\n");
    /// let edit = vim.loaded_edit(b"aXc\n").unwrap();
    /// assert_eq!((edit.at, edit.len, edit.text.as_str()), (1, 1, "X"));
    /// ```
    pub fn loaded_edit(&mut self, bytes: &[u8]) -> Option<Edit> {
        let text = String::from_utf8_lossy(bytes);
        self.buffer_state.lossy = matches!(text, alloc::borrow::Cow::Owned(_));
        let walking = self.buffer_state.undone.walking.take();
        if text == self.buffer_state.text {
            return None;
        }
        let synthetic = minimal_edit(0, &self.buffer_state.text, &text, false);
        let at = counted(synthetic.at);
        let top = self.buffer_state.text[..at].matches('\n').count();
        // Not `synthetic.text.len()` whole: a trailing `\n` of the
        // inserted text is the *next* line's own start, not this
        // one's, and would count one line too many.
        let put = synthetic.text.strip_suffix('\n').unwrap_or(&synthetic.text);
        let bottom = text[..at + put.len()].matches('\n').count();
        let lines = self.line_count();
        self.buffer_state.text = text.into_owned();
        self.marked(&synthetic);
        match walking {
            Some(redo) => self.undone_cursor(top, bottom, redo, lines),
            None => self.window.cursor = self.window.cursor.min(self.bound()),
        }
        self.resettled();
        Some(synthetic)
    }

    /// The cursor onto a char boundary, then Normal mode's clamp: what
    /// `loaded` leaves the cursor at, and what a `Place` restored by
    /// `opened` is put through too.
    pub(crate) fn resettled(&mut self) {
        while !self.buffer_state.text.is_char_boundary(self.window.cursor) {
            self.window.cursor -= 1;
        }
        if self.mode == Mode::Normal {
            self.clamp();
        }
    }

    /// One input in the current mode: the key its press names, run as
    /// its origin says. A message showing or shown goes with it, so
    /// the View is shown again.
    ///
    /// This is the engine's one entry. A key a person typed comes in
    /// as `TYPED`, a macro's as `FED` and a `.`'s as `REPEAT`;
    /// `released` says a failed prefix let this key go, which is the
    /// one thing that keeps it from being looked up in the keymap
    /// again. Whose it is it keeps through that release — a macro's
    /// key is still the macro's, so its edits join that run's one
    /// revision and a bell still drops it. A code no `Key` stands for
    /// is nothing here, and the queue moves on.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('x'), origin::FED, &none));
    /// assert_eq!(vim.text(), "bc\n");
    /// ```
    pub fn key(&mut self, input: Input) -> Effect {
        let past = input.released;
        let Some(key) = self.took(input) else { return Effect::Nothing };
        let effect = self.processed(key, past);
        self.absolute_effect(effect)
    }

    /// Retain a host-handled key without its ordinary editing action.
    /// Origin, replay and the retained press are identical to [`Self::key`].
    /// The host owns recording and still charges its normal input budget.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// vim.consumed(keyed(Key::Enter, origin::TYPED, &press));
    /// assert_eq!(vim.text(), "abc\n");
    /// assert_eq!(vim.taken().unwrap().press.key, Key::Enter.code());
    /// ```
    pub fn consumed(&mut self, input: Input) {
        if self.took(input).is_some() {
            self.message.clear();
        }
    }

    fn took(&mut self, input: Input) -> Option<Key> {
        let key = key_of(&input.press)?;
        let past = input.released;
        // A `.`'s keys replay, a key a prefix let go among them: the
        // release says this key is not looked up again and nothing
        // about whose it is, so it records no new last change.
        self.repeat.replaying = input.origin == origin::REPEAT;
        // A release is this key's second arrival: it was recorded,
        // and it ended a join, the first time.
        let typed = !past && input.origin == origin::TYPED;
        if typed {
            self.macros.joined = false;
        }
        self.macros.fed = matches!(input.origin, origin::FED | origin::REPEAT);
        self.taken = Some(input);
        Some(key)
    }

    /// The input the engine last took: what the host reads for the
    /// press to give the keys that input asks it to feed.
    #[must_use]
    pub const fn taken(&self) -> Option<&Input> {
        self.taken.as_ref()
    }

    /// Whether the input now running was fed rather than typed,
    /// which is what joins a replay's edits into one revision.
    #[must_use]
    pub const fn fed(&self) -> bool {
        self.macros.fed
    }

    /// The input just run is done with: what fed it ends here, so
    /// nothing after it joins that revision. The host says it once
    /// the outcome has been performed; the engine sets the context
    /// again at the key itself.
    pub const fn unfed(&mut self) {
        self.macros.fed = false;
    }

    /// Take the last yank's exact half-open source-byte segments once.
    /// The host owns presentation, time and input-origin policy.
    ///
    /// ```
    /// use reovim_plugin_vim::{Vim, Key, keyed};
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// for _ in 0..2 {
    ///     vim.key(keyed(Key::Char('y'), origin::TYPED, &press));
    /// }
    /// assert_eq!(vim.take_yank(), Some(vec![(0, 4)]));
    /// assert_eq!(vim.take_yank(), None);
    /// ```
    pub const fn take_yank(&mut self) -> Option<Vec<(usize, usize)>> {
        self.yank.take()
    }

    /// The prefix the engine is still holding let go without being
    /// run: what a refused outcome leaves, the queue behind it being
    /// the host's own to drop.
    pub fn unheld(&mut self) {
        self.held = Held::default();
    }

    /// The macro being recorded, which `/self/vim/recording` reads.
    #[must_use]
    pub const fn recording(&self) -> Option<char> {
        self.macros.recording
    }

    /// The bindings as `/self/vim/keymap` prints them, one a line.
    #[must_use]
    pub fn bindings(&self) -> String {
        self.keymap.text()
    }

    /// What Vim says in its row until the next key.
    #[must_use]
    pub fn said(&self) -> &str {
        &self.message
    }

    /// Say `message` until the next key: what a host worded in Vim's
    /// name — a greeting, a refusal of an operation — goes here, as
    /// a key's own word does.
    pub fn say(&mut self, message: String) {
        self.noted(6, message);
    }

    /// The current notice's generation, severity and text. A host publishes
    /// it after each input, preserving repeated text across inputs.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.say("saved".into());
    /// let first = vim.notice().0;
    /// vim.say("saved".into());
    /// assert_ne!(vim.notice().0, first);
    /// assert_eq!(vim.notice().1, 6);
    /// ```
    #[must_use]
    pub fn notice(&self) -> (u64, u8, &str) {
        (self.message_seq, self.message_level, &self.message)
    }

    fn noted(&mut self, level: u8, message: String) {
        self.message_seq = self.message_seq.wrapping_add(1);
        self.message_level = level;
        self.message = message;
    }

    /// What was said, taken: a host that prints it instead of showing
    /// the row — a run of one of Vim's own names, a line of `init` —
    /// takes it, and the row says nothing.
    pub fn saying(&mut self) -> String {
        core::mem::take(&mut self.message)
    }

    /// The region size at the head of a frame. Rows govern scrolling;
    /// changed columns let screen motions infer their new column.
    /// [`Vim::view`] supplies the rows again when drawing.
    pub const fn resized(&mut self, rows: usize, columns: usize) {
        self.window.rows = rows;
        if self.window.columns != columns {
            self.window.columns = columns;
            self.reflowed();
        }
    }

    /// The draft this stay is over, `None` before the first
    /// [`Vim::opened`]: an rd the engine was handed and hands back.
    #[must_use]
    pub const fn buffer(&self) -> Option<Rd> {
        self.window.buffer
    }

    /// What that draft is over, `None` for a Buffer over nothing.
    #[must_use]
    pub const fn source(&self) -> Option<Rd> {
        self.window.source
    }

    /// The alternate Buffer, `#`: the source of the one left last.
    #[must_use]
    pub const fn alternate(&self) -> Option<Rd> {
        self.window.alt
    }

    /// Where a [`Goto`] into another Buffer is to land: the host sets
    /// it once the ask has gone out, and the [`Vim::opened`] that
    /// finds the new Buffer takes it.
    pub const fn arrive_at(&mut self, goto: Goto) {
        self.arrive = Some(goto);
    }

    /// That landing, taken before anything of a stay can fail.
    pub const fn arrival(&mut self) -> Option<Goto> {
        self.arrive.take()
    }

    /// The marks set now, which `/self/vim/marks` prints: each name,
    /// where it stands, and the source a file mark is of, whose path
    /// is the host's to spell. The local marks come first.
    #[must_use]
    pub fn marks(&self) -> Vec<(char, Pos, Option<Rd>)> {
        let order = ('a'..='z').chain(['\'', '.', '[', ']', '<', '>']);
        let mut out: Vec<(char, Pos, Option<Rd>)> = order
            .filter_map(|name| {
                self.buffer_state
                    .marks
                    .local
                    .get(&name)
                    .map(|&pos| (name, pos, None))
            })
            .collect();
        out.extend(
            self.files
                .iter()
                .map(|(&name, &(source, pos))| (name, pos, Some(source))),
        );
        out
    }

    /// The jump list, oldest first, and which entry it stands at,
    /// which `/self/vim/jumps` prints: each entry's place, and the
    /// source it is of where that is not this Buffer's.
    #[must_use]
    pub fn jumps(&self) -> (usize, Vec<(Pos, Option<Rd>)>) {
        let here = self.window.source;
        let list = self
            .window
            .jumps
            .list
            .iter()
            .map(|jump| (jump.pos, jump.source.filter(|&s| Some(s) != here)))
            .collect();
        (self.window.jumps.at, list)
    }

    /// The keys a failed prefix let go, in the order they were taken,
    /// for the host to put at the front of its queue; empty once
    /// there are none.
    ///
    /// The whole batch at once, and the engine keeps no copy: each
    /// input carries the origin it was taken with and `released`, so
    /// the queue alone says whose a released key is and a bell can
    /// drop a macro's while it keeps a person's.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Effect, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// vim.bind("xy", "write");
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// let typed = |key| keyed(key, origin::TYPED, &none);
    /// assert_eq!(vim.key(typed(Key::Char('x'))), Effect::Nothing);
    /// vim.key(typed(Key::Char('p')));
    /// for input in vim.released() {
    ///     assert_eq!(input.origin, origin::TYPED, "the person's still");
    ///     vim.key(input);
    /// }
    /// assert_eq!(vim.text(), "bac\n");
    /// ```
    pub fn released(&mut self) -> Vec<Input> {
        let mut inputs = core::mem::take(&mut self.held.released);
        for input in &mut inputs {
            input.released = true;
        }
        inputs
    }

    /// A bell or the replay budget: what a macro fed goes and what a
    /// person typed stays. So a macro that ends inside a prefix
    /// cannot be finished by the next typed key.
    ///
    /// Only what the engine still holds: what it has let go is the
    /// host's queue's, which sweeps it by the same origin.
    pub fn cancel(&mut self) {
        self.held.keys.retain(|input| input.origin == origin::TYPED);
    }

    /// The keymap at `key`, before anything else this key would do:
    /// `Some` where the map took it, `None` where the key is itself.
    ///
    /// `past` says the key is one a failed prefix let go, which is not
    /// looked up again — but for an Alt the map knows alone, which
    /// nvim runs wherever it arrives.
    ///
    /// Named for the key and not `bound` alone: `bound()` is already
    /// the last byte the cursor may take (motion.rs).
    fn bound_key(&mut self, key: Key, past: bool) -> Option<Effect> {
        if self.repeat.replaying
            || !(matches!(self.mode, Mode::Normal | Mode::Visual(_))
                || matches!(self.mode, Mode::Insert | Mode::Replace)
                    && matches!(key, Key::ShiftEnter | Key::CtrlEnter))
            || self.pending.key.is_some()
            || self.pending.operator.is_some()
        {
            return None;
        }
        if key == Key::Char('q')
            && self.macros.recording.is_some()
            && self.held.keys.is_empty()
        {
            return None;
        }
        let alone = self.held.keys.is_empty()
            && matches!(key, Key::Alt(_))
            && self.keymap.fact(&[key]) != Fact::None;
        let counted = self.pending.count > 0 || self.pending.register.is_some();
        if !alone && (past || counted) {
            return None;
        }
        if counted {
            // nvim runs a mapped Alt behind a count and behind a
            // register alike, and neither reaches the line.
            self.pending = Pending::default();
        }
        self.hold()
    }

    /// The input now running held with the keys before it, and what
    /// the map makes of them all.
    fn hold(&mut self) -> Option<Effect> {
        self.held.keys.extend(self.taken.clone());
        let keys: Vec<Key> = self
            .held
            .keys
            .iter()
            .filter_map(|input| key_of(&input.press))
            .collect();
        self.held.shorter = None;
        match self.keymap.fact(&keys) {
            Fact::Exact(line) => {
                self.held.keys.clear();
                Some(self.binding(&line))
            }
            fact @ Fact::Longer(_) => {
                self.arm_binding(fact);
                Some(Effect::Nothing)
            }
            Fact::Prefix => Some(Effect::Nothing),
            Fact::None if keys.len() == 1 => {
                self.held.keys.clear();
                None
            }
            Fact::None => Some(self.failed(&keys)),
        }
    }

    /// Keys that began no binding after all: the longest head that is
    /// a binding runs, and everything after it is let go as it was
    /// taken.
    fn failed(&mut self, keys: &[Key]) -> Effect {
        let bound = |end: usize| match self.keymap.fact(&keys[..end]) {
            Fact::Exact(line) | Fact::Longer(line) => Some((end, line)),
            Fact::Prefix | Fact::None => None,
        };
        let (head, line) = (1..keys.len())
            .filter_map(bound)
            .next_back()
            .map_or((0, None), |(end, line)| (end, Some(line)));
        let rest = self.held.keys.split_off(head);
        self.held.keys.clear();
        self.held.released.extend(rest);
        line.map_or(Effect::Nothing, |line| self.binding(&line))
    }

    /// A binding's line, through the `:` door and settled as a typed
    /// line is. In visual it leaves visual first, as a typed `:` does,
    /// so the line finds no live selection, and then it runs with
    /// `'<,'>` put on the line as text, as nvim's `:` from a
    /// selection does, typed or mapped — `ex` reads it off the front
    /// the same way either line came to hold it. A line of its own
    /// address keeps it, as `:'<,'>%s` does in nvim, so this is put
    /// on only where there is none.
    fn binding(&mut self, line: &str) -> Effect {
        let selected = matches!(self.mode, Mode::Visual(_));
        if selected {
            self.leave_visual();
        }
        // `run`'s own settle is no part of this: the lookup answers
        // only where nothing is pending, so `repeat.record` is empty
        // wherever a binding runs and there is nothing to settle.
        if selected && !command::addressed_by(line) {
            let line = alloc::format!("'<,'>{line}");
            return self.ex(&line);
        }
        self.ex(line)
    }

    /// The locator of the text view: `LINE`, `LINE:COL` under `col`,
    /// `FIRST-LAST` for several lines. With `col`, character and block
    /// selections report their corners in 1-based byte columns.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.locator(false, None), "1");
    /// vim.loaded(b"one\ntwo\n");
    /// vim.goto("2:3");
    /// assert_eq!(vim.locator(false, None), "2");
    /// assert_eq!(vim.locator(true, None), "2:3");
    /// ```
    #[must_use]
    pub fn locator(&self, col: bool, range: Option<(usize, usize)>) -> String {
        let Some((from, to)) = range else { return self.here(col) };
        if col
            && let Some(last) = self.buffer_state.last_visual
            && let Some(&lo) = self.buffer_state.marks.local.get(&'<')
            && let Some(&hi) = self.buffer_state.marks.local.get(&'>')
            && (from, to) == (lo.line, hi.line)
        {
            return selection_locator(col, last.kind, lo, hi);
        }
        line_locator(from, to)
    }

    /// Where the cursor is: its line, and its column beside it under
    /// `col`.
    fn here(&self, col: bool) -> String {
        if let Mode::Visual(kind) = self.mode {
            let lo = self.pos_at(self.window.anchor.min(self.window.cursor));
            let hi = self.pos_at(self.window.anchor.max(self.window.cursor));
            return selection_locator(col, kind, lo, hi);
        }
        let at = self.pos_at(self.window.cursor);
        if !col {
            return alloc::format!("{}", at.line + 1);
        }
        alloc::format!("{}:{}", at.line + 1, at.column + 1)
    }

    /// The cursor where `locator` names, in the grammar [`Self::locator`]
    /// writes: `LINE`, `LINE:COL`, `FROM-TO` and `LINE:COL-LINE:COL`,
    /// line ranges selecting whole lines with the cursor on the first.
    /// A column range lands at its start. A line past the last is the last,
    /// as `+N` is, and the landing is a jump, as `G`'s is.
    ///
    /// A locator this view cannot read belongs to another domain
    /// (`px12,34` for a canvas, `t1m23.4s` for media): it is said back
    /// and nothing moves. No registry tells them apart — text's own
    /// accepts numbered positions and Markdown heading fragments.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"one\ntwo\n");
    /// vim.goto("2:3");
    /// assert_eq!(vim.position(), (1, 2));
    /// ```
    pub fn goto(&mut self, locator: &str) -> Effect {
        self.place_reference(locator, true)
    }

    /// Apply a locator after crossing files. The departure recorded the jump.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"a\nb\n");
    /// vim.open_locator("2");
    /// assert_eq!(vim.position(), (1, 0));
    /// ```
    pub fn open_locator(&mut self, locator: &str) -> Effect {
        self.place_reference(locator, false)
    }

    fn place_reference(&mut self, locator: &str, record: bool) -> Effect {
        let (line, column, last) = match self.reference_place(locator) {
            Ok(place) => place,
            Err(message) => {
                return self.error(&alloc::format!("{message}: {locator}"));
            }
        };
        if record {
            self.set_previous();
        }
        if let Some(last) = last {
            self.tree_selected = None;
            self.mode = Mode::Visual(Visual::Line);
            self.window.anchor = self.at_line(last);
            self.begin(self.at_line(line));
            return Effect::Moved;
        }
        let Some(column) = column else {
            self.begin(self.at_line(line));
            return Effect::Moved;
        };
        let pos = Pos { line: line.max(1) - 1, column: column.max(1) - 1 };
        self.window.cursor = self.byte_at(pos);
        self.clamp();
        self.window.want = self.wanted();
        Effect::Moved
    }

    fn reference_place(
        &self,
        locator: &str,
    ) -> Result<(usize, Option<usize>, Option<usize>), &'static str> {
        if let Some(slug) = locator.strip_prefix('#') {
            return heading_line(self.text(), slug)
                .map(|line| (line, None, None))
                .ok_or("Heading not found");
        }
        placed(locator).ok_or("E: invalid locator")
    }

    /// KEYS bound to LINE, which `/self/vim/bin/bind` runs: no LINE
    /// takes the binding away, and there is no `unbind`.
    ///
    /// KEYS is the key notation, `<Leader>` among its names, and LINE
    /// is a `:` line kept as typed and not read until its key. The
    /// keymap cell is a script of one `bind KEYS LINE` a line, read
    /// back at blanks, so KEYS holds no blank — nvim's `:map` spells
    /// one `<Space>` — and LINE holds no line end.
    pub fn bind(&mut self, keys: &str, line: &str) -> Effect {
        self.bind_with_doc(keys, line, "")
    }

    /// Bind a command with an optional presentation description.
    pub fn bind_with_doc(
        &mut self,
        keys: &str,
        line: &str,
        doc: &str,
    ) -> Effect {
        self.bind_when(keys, line, doc, "")
    }

    /// Bind when every whitespace-separated name=value pair matches.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_when("gx", "quit", "", "place=side");
    /// assert!(vim.bindings().contains("bind -in place=side gx quit"));
    /// ```
    pub fn bind_when(
        &mut self,
        keys: &str,
        line: &str,
        doc: &str,
        condition: &str,
    ) -> Effect {
        let conditions = match keymap::conditions(condition) {
            Ok(pairs) => pairs,
            Err(bad) => return self.refused(bad),
        };
        if keys.is_empty() {
            return self.error("E471: Argument required");
        }
        if keys.contains(char::is_whitespace) {
            return self.refused(keys);
        }
        if line.contains(['\n', '\r']) {
            return self.refused(line);
        }
        let Some(read) = self.keymap.read(keys) else {
            return self.refused(keys);
        };
        if keys.len() > 64
            || line.len() > 4096
            || doc.len() > 256
            || condition.len() > 4096
        {
            return self.error("E: keymap refused: NoSpace");
        }
        let changed = self.keymap.put(&read, keys, line, doc, conditions);
        if !changed && line.is_empty() {
            return self.error("E31: No such mapping");
        }
        if !changed {
            return self.error("E: keymap refused: NoSpace");
        }
        self.refresh_held_binding();
        Effect::Moved
    }

    /// `E474` naming the argument that was refused.
    fn refused(&mut self, arg: &str) -> Effect {
        self.error(&alloc::format!("E474: Invalid argument: {arg}"))
    }

    fn processed(&mut self, key: Key, past: bool) -> Effect {
        let shown = !self.message.is_empty();
        self.message.clear();
        self.found.shown = None;
        let taken = self.bound_key(key, past);
        let effect = taken.unwrap_or_else(|| self.acted(key));
        let message = shown || !self.message.is_empty();
        if message && effect == Effect::Nothing {
            Effect::Moved
        } else {
            effect
        }
    }

    /// An `Alt` no binding knows, let go as `<Esc>` and its char in
    /// the origin and with the press this key was taken with, as
    /// every key a failed prefix is let go with.
    fn let_alt_go(&mut self, c: char) {
        let Some(taken) = self.taken.clone() else { return };
        for key in [Key::Esc, Key::Char(c)] {
            self.held.released.push(keyed(key, taken.origin, &taken.press));
        }
    }

    /// What a key no binding took does: the mode's own arm, and the
    /// bookkeeping of the change it may have made.
    ///
    /// An `Alt(c)` reaching here is `<Esc>` then `c`, as nvim has it
    /// in every mode — insert, visual, the `:` line, and normal, of
    /// which its help says nothing.
    fn acted(&mut self, key: Key) -> Effect {
        if self.mode == Mode::Window {
            return self.window_key(key);
        }
        if matches!(self.mode, Mode::Normal | Mode::Insert)
            && self.pending.operator.is_none()
            && self.pending.key.is_none()
            && let Some(command) = self.quick_focus(key)
        {
            self.pending = Pending::default();
            let effect = Effect::Window(command);
            self.settle(&effect);
            return effect;
        }
        if let Some(effect) = self.paged_key(key) {
            return effect;
        }
        if self.scripted && matches!(self.mode, Mode::Insert | Mode::Replace) {
            self.resolving = Some(key);
            return self.taken.clone().map_or(Effect::Nothing, Effect::Resolve);
        }
        self.acted_by(key, None)
    }

    fn acted_by(&mut self, key: Key, decision: Option<Outcome>) -> Effect {
        if let Some(Outcome::Release(released)) = &decision {
            self.release(&released.keys);
            return Effect::Nothing;
        }
        if let Key::Alt(c) = key
            && decision.is_none()
        {
            // Let go in the origin this key was taken with, and with
            // its press, as every key a prefix lets go is.
            self.let_alt_go(c);
            return Effect::Nothing;
        }
        if !self.repeat.replaying {
            self.repeat.record.push(key);
        }
        self.buffer_state.undone.walking = None;
        // While a `/` or `?` line is open the cursor stands on what
        // the preview found; the change the line runs begins where
        // the line was opened, which is where undo belongs.
        let origin = self
            .preview
            .map_or_else(|| self.window.cursor, |preview| preview.cursor);
        let before = self.position_of(self.inside(origin));
        self.buffer_state.undone.want = self.window.want;
        // Caught before the mode this key leaves: a block insert's
        // Esc is still Insert here, so `finish_block`'s own edits, on
        // the way out, still read as typed; a `c` that enters Insert
        // is still Normal here, so its own delete does not.
        let typed = matches!(self.mode, Mode::Insert | Mode::Replace);
        let effect = match self.mode {
            Mode::Normal => self.normal(key),
            Mode::Insert | Mode::Replace => match decision {
                Some(outcome) => self.inserted(outcome),
                None => self.insert(key),
            },
            Mode::Command | Mode::Window => Effect::Nothing,
            Mode::Visual(kind) => {
                let effect = self.visual(kind, key);
                self.settle(&effect);
                effect
            }
        };
        if matches!(effect, Effect::Pair(_)) {
            return effect;
        }
        self.around(before, typed, effect)
    }

    /// The bookkeeping around one act: the change it made, the column
    /// a vertical motion will want, and the end a selection reaches.
    /// `before` and `typed` are read before the act, the key being
    /// free to leave the mode it was read in.
    ///
    /// Both doors into the engine's work come through here: a key
    /// through `acted`, and a motion that waited for its list through
    /// `matched`.
    pub(crate) fn around(
        &mut self,
        before: (usize, usize),
        typed: bool,
        mut effect: Effect,
    ) -> Effect {
        self.changing(before, &mut effect, typed);
        if !core::mem::take(&mut self.keep_want) {
            self.window.want = self.wanted();
        }
        if matches!(self.mode, Mode::Visual(_)) {
            self.window.to_end = self.window.want == usize::MAX;
        }
        effect
    }

    /// The number the next outcome that waits is answered by: the one
    /// counting, a search's own `epoch` drawn from it too, so no two
    /// waits share a number and a reply of an older one is stale by
    /// its number alone.
    pub(crate) const fn continuing(&mut self) -> u64 {
        self.continuation += 1;
        self.continuation
    }

    /// The door a declared reply comes back through: its `kind` says
    /// which answer it is — the clipboard's text, or a refusal — and
    /// the continuation it carries says which wait it answers. A
    /// number no wait has is nothing.
    ///
    /// What a resolver's own outcomes are answered by is its own:
    /// a draft's bytes go to `loaded` and to the `opened` a stay
    /// begins with, a completion's candidates to `listed` and
    /// `offer`, and a search's matches to [`Vim::matched`], each a
    /// typed call of Vim's and no record of the contract's.
    pub fn reply(&mut self, reply: &Reply) -> Effect {
        let answers_a_put =
            matches!(reply.kind, reply::PASTED | reply::REFUSED);
        if answers_a_put && let Some(put) = self.waited(reply.continuation) {
            return self.put_back(reply, put);
        }
        match reply.kind {
            reply::REFUSED => self.refusal(reply),
            _ => Effect::Nothing,
        }
    }

    /// The put that waited on this number, answered: it goes on with
    /// the clipboard's text, or says E353 where there was none.
    fn put_back(&mut self, reply: &Reply, put: Put) -> Effect {
        let before = self.position();
        let mut effect = if reply.kind == reply::PASTED {
            self.put_text(&reply.text, put)
        } else {
            self.error("E353: Nothing in register +");
            Effect::Moved
        };
        // A put, never typing, whatever mode asked for it.
        self.changing(before, &mut effect, false);
        self.settle(&effect);
        effect
    }

    /// An outcome the host could not perform, worded here: what it
    /// refused and why. It rings, which ends a replay, and the prefix
    /// the engine was holding goes with it; the queue behind it is
    /// the host's own to drop.
    fn refusal(&mut self, reply: &Reply) -> Effect {
        let why = if reply.error == Error::NoSpace as u64 {
            ": no space"
        } else {
            ""
        };
        self.error(&alloc::format!("E: {} refused{why}", reply.text));
        self.unheld();
        Effect::Nothing
    }

    /// The put waiting on `continuation`, taken; `None` where nothing
    /// waits or the number is not the one it asked with.
    fn waited(&mut self, continuation: u64) -> Option<Put> {
        let waiting = self.put.filter(|put| put.continuation == continuation);
        waiting.inspect(|_| self.put = None)
    }

    /// The `\n` Vim writes at the end of a last line that has none, as
    /// `fixendofline` does: its own edit, through `marked`, since it
    /// reaches no key's `changing`.
    pub fn fixed_eol(&mut self) -> Option<Edit> {
        if self.buffer_state.text.is_empty()
            || self.buffer_state.text.ends_with('\n')
        {
            return None;
        }
        let at = self.buffer_state.text.len();
        self.buffer_state.text.push('\n');
        let edit = edited(at, 0, String::from("\n"), false);
        self.marked(&edit);
        Some(edit)
    }

    /// The cursor to the byte `at`, at its line's first non-blank:
    /// where the Client said to begin, and the column wanted from
    /// then on, as nvim's `beginline` sets `w_set_curswant`.
    pub fn begin(&mut self, at: usize) {
        self.window.cursor = self.first_non_blank(at.min(self.bound()));
        self.clamp();
        self.window.want = self.wanted();
    }

    /// Enter Insert at a UTF-8 byte boundary supplied by the host.
    /// Invalid positions leave the cursor and mode unchanged.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"fipe> ");
    /// vim.insert_at(6);
    /// assert_eq!(vim.mode(), reovim_plugin_vim::Mode::Insert);
    /// assert_eq!(vim.position(), (0, 6));
    /// ```
    pub fn insert_at(&mut self, at: usize) -> Effect {
        if !self.buffer_state.text.is_char_boundary(at) {
            return self.error("E: invalid Insert position");
        }
        self.window.cursor = at;
        self.window.want = self.wanted();
        self.indent = 0;
        self.enter_insert()
    }

    /// The text the Buffer held when it was opened, whole: cleared
    /// first, so two files of the same bytes are two Buffers, then
    /// `marks` too, so its index describes this empty start truly;
    /// `loaded`'s own diff over it then builds the index for what is
    /// read in, exact by construction, needing no reindex after.
    ///
    /// The `Place` this draft left behind is restored first when
    /// there is one and `line` is 0, else the cursor is put at the
    /// line the Client was started at, counted from 1, 0 being the
    /// first line, where it begins without one. Only then, and only
    /// when `arrive` (see that field) names this source, is it jumped
    /// to: a file mark elsewhere must land on the Buffer's own kept
    /// place, undo list and local marks, not before they are there.
    /// `jump_to`'s own `land` tells a jump-list crossing from a file
    /// mark's, so 01.1's one line still does the whole of it.
    ///
    /// An empty jump list is seeded here at line 0 of this Buffer:
    /// nvim's own list already holds one entry from the start, `'`
    /// already the valid mark there too (`found_mark`'s own default
    /// answers the same position without needing an entry for it).
    /// `start` sets `source` before calling this, so the seed is
    /// named. The list is empty again only when its one entry was
    /// never named and a later `leave` forgot it, or a walk found it
    /// standing on the cursor's own line and dropped it (`Jumps::
    /// clean`) — seeding the new Buffer's own line 0 then is sound.
    pub fn opened(
        &mut self,
        over: Rd,
        source: Option<Rd>,
        bytes: &[u8],
        rows: usize,
        line: u64,
        arrive: Option<Goto>,
    ) {
        self.buffer_state.paging = None;
        self.row_wait = None;
        self.window.row_top = None;
        self.row_want = None;
        self.tree_wait = None;
        self.tree_selected = None;
        self.arrived(source);
        self.window.buffer = Some(over);
        self.window.source = source;
        self.window.rows = rows;
        // A stay's own first list is numbered like every other wait,
        // so no outcome ever waits on 0: `marked` moves it from here
        // on, and a text no edit has touched has this number still.
        self.found.epoch = self.continuing();
        self.buffer_state = self.buffers.remove(&over).unwrap_or_default();
        self.loaded(bytes);
        let place =
            (line == 0).then(|| self.window.remembered.remove(&over)).flatten();
        if let Some(Place { cursor, top, options, folds }) = place {
            self.window.cursor = self.byte_at(cursor);
            self.window.top = top;
            self.window.view_options = options;
            self.window.folds.restore(folds);
            self.resettled();
            // nvim's `buflist_getfpos` sets `w_set_curswant`
            // after it restores the cursor, as `begin` does for
            // a Buffer that left no `Place` behind.
            self.window.want = self.wanted();
        } else {
            self.window.folds.restore(folds::State::default());
            self.begin(self.beginning(line));
        }
        self.window
            .folds
            .prepare(&self.buffer_state.text, &self.window.view_options);
        if self.window.jumps.list.is_empty() {
            let source = self.window.source;
            self.window.jumps.push(Jump { source, pos: Pos::default() });
        }
        if let Some(goto) = arrive
            && Some(goto.over) == self.window.source
        {
            self.jump_to(goto.pos, goto.land);
        }
    }

    fn arrived(&mut self, source: Option<Rd>) {
        if let Some(left) =
            self.window.left.take().filter(|left| Some(*left) != source)
        {
            self.window.alt = Some(left);
        }
        if self.window.alt == source {
            self.window.alt = None;
        }
    }

    pub fn forgot(&mut self, draft: Rd, source: Option<Rd>) {
        self.buffers.remove(&draft);
        self.window.remembered.remove(&draft);
        for window in self.windows.values_mut() {
            window.forgot(draft, source);
        }
        if let Some(source) = source {
            self.window.jumps.forget(source);
        }
    }

    /// Forget a draft whose source Resource has also retired.
    /// Ordinary draft closure uses `forgot`; its source may still reopen.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(1), Some(Rd(2)), b"x\n", 23, 0, None);
    /// vim.leave();
    /// vim.retired(Rd(1), Rd(2));
    /// assert_eq!(vim.alternate(), None);
    /// ```
    pub fn retired(&mut self, draft: Rd, source: Rd) {
        self.forgot(draft, Some(source));
        self.window.left = self.window.left.filter(|rd| *rd != source);
        self.window.alt = self.window.alt.filter(|rd| *rd != source);
        for window in self.windows.values_mut() {
            window.left = window.left.filter(|rd| *rd != source);
            window.alt = window.alt.filter(|rd| *rd != source);
        }
    }

    /// Where `opened` begins with no kept `Place`: the byte line
    /// `line` starts at, counted from 1, or the text's start with 0.
    fn beginning(&self, line: u64) -> usize {
        if line == 0 {
            0
        } else {
            self.at_line(usize::try_from(line).unwrap_or(usize::MAX))
        }
    }

    /// End the active binding. Buffer state is retained by draft rd;
    /// the window remembers its view separately. Session state survives.
    /// A second leave without an opened Buffer overwrites neither.
    ///
    /// Every door a Buffer is left by is a jump, the cursor's own
    /// place pushed, unless the stay ends by a walk of the jump list
    /// itself: `arrive`'s own `WALKED` tells that door from
    /// every other one, set after the ask went out and read here
    /// before the swap's own `start` can take it. The entries naming
    /// no source at all are then dropped, nothing left to come back
    /// to a Buffer over nothing by.
    pub fn leave(&mut self) {
        self.row_wait = None;
        self.window.row_top = None;
        self.row_want = None;
        self.tree_wait = None;
        self.tree_selected = None;
        let walked =
            self.arrive.as_ref().is_some_and(|g| g.land == Land::Walked);
        if self.window.buffer.is_some() && !walked {
            let pos = self.pos_at(self.window.cursor);
            self.window.jumps.push(Jump { source: self.window.source, pos });
        }
        if let Some(buffer) = self.window.buffer.take() {
            self.window.folds.pause();
            self.window.left = self.window.source;
            self.window.remembered.insert(
                buffer,
                Place {
                    cursor: self.pos_at(self.window.cursor),
                    top: self.window.top,
                    options: self.window.view_options.clone(),
                    folds: self.window.folds.clone(),
                },
            );
            self.buffers
                .insert(buffer, core::mem::take(&mut self.buffer_state));
        }
        self.window.cursor = 0;
        self.window.top = 0;
        self.window.want = 0;
        self.window.jumps.forget_unnamed();
        self.mode = Mode::default();
        self.replacing = replace::Replacing::default();
        self.pending = Pending::default();
        self.resolving = None;
        self.joining = false;
        self.held = Held::default();
        self.found = Found::default();
        self.preview = None;
        self.macros.fed = false;
        self.macros.joined = false;
        self.bell = false;
        self.global = global::Global::default();
        self.keep_want = false;
        self.indent = 0;
        self.clipboard = None;
        self.put = None;
        self.window.anchor = 0;
        self.window.to_end = false;
        self.window.block = None;
        self.message.clear();
        self.repeat.record.clear();
        self.repeat.first = false;
        self.prompt.at = char::default();
        self.prompt.before = Mode::default();
        self.prompt.text.clear();
        self.window.source = None;
    }

    /// A Buffer over nothing gains `rd` as its source: every jump it
    /// made while it had none is `rd`'s now, so it is still tracked
    /// once this Buffer is left and later found again by name.
    pub fn sourced(&mut self, rd: Rd) {
        let draft = self.window.buffer;
        let windows = self.windows.values_mut().filter(|w| w.buffer == draft);
        let shown = core::iter::once(&mut self.window).chain(windows);
        for window in shown.filter(|w| w.source.is_none()) {
            window.jumps.named(rd);
            window.source = Some(rd);
        }
    }

    /// The byte line `n` starts at, counted from 1 and clamped to the
    /// last line: the tty's `+N`, which only whoever holds the text
    /// can find.
    pub(crate) fn at_line(&self, n: usize) -> usize {
        let line = n.max(1) - 1;
        self.line_at(line.min(self.line_count() - 1)).unwrap_or(0)
    }

    /// Scroll only far enough to keep the cursor in the visible rows.
    fn scrolled(&mut self, height: usize) {
        let height = height.max(1);
        let line = self.position().0;
        if line < self.window.top {
            self.window.top = line;
        } else if line >= self.window.top.saturating_add(height) {
            self.window.top = line + 1 - height;
        }
    }

    /// One effect made in Vim's name by something no key typed — a
    /// run of one of Vim's own `bin` names, a `:` line — with the
    /// bookkeeping a key's own effect gets: the row's word begins
    /// empty, and what the effect changed is marked as a change that
    /// was never typing.
    pub fn ran(&mut self, made: impl FnOnce(&mut Self) -> Effect) -> Effect {
        self.message.clear();
        let before = self.position();
        let mut effect = made(self);
        self.changing(before, &mut effect, false);
        self.absolute_effect(effect)
    }

    /// The one record a frame reads of the resolver: the mode, what a
    /// command has typed so far, and the continuation an outcome
    /// waits on. Read once beside [`Vim::view`]; the host reads no
    /// field beside it, the row's own word being in the `View` the
    /// same read answers.
    #[must_use]
    pub fn state(&self) -> State {
        State {
            mode: self.mode.code(),
            showcmd: self.showcmd(),
            waiting: self.waited_on(),
        }
    }

    /// The continuation an outcome is waiting to be answered on: a
    /// search's own list while a motion waits on it, else the put
    /// waiting for the clipboard, and 0 where nothing waits.
    const fn waited_on(&self) -> u64 {
        if let Some(waiting) = &self.row_wait {
            return waiting.request.epoch;
        }
        if let Some(waiting) = &self.tree_wait {
            waiting.epoch()
        } else if self.waiting() {
            self.found.epoch
        } else if let Some(put) = self.put {
            put.continuation
        } else {
            0
        }
    }

    /// What to show in a region of `rows` rows: the first byte of the
    /// first line shown, which moves to keep the cursor in it, the
    /// cursor itself and its shape, the selection and the search
    /// matches as byte spans, and the status word.
    #[must_use]
    pub fn view(&mut self, rows: usize) -> window::View {
        self.window.rows = rows;
        // The colon prompt borrows display rows without moving in the file.
        if self.mode != Mode::Command || self.prompt.at != ':' {
            self.scrolled(rows);
        }
        let height = rows.max(1);
        // A `/` or `?` line opened from visual draws its selection
        // still, stretched to the entry the preview shows.
        let mode = match self.mode {
            Mode::Command if self.preview.is_some() => self.prompt.before,
            mode => mode,
        };
        let selected = match mode {
            Mode::Visual(kind) => {
                self.selection_spans(kind, self.window.top, height)
            }
            _ => Vec::new(),
        };
        let room = SPANS - selected.len().min(SPANS);
        let marks = self.search_spans(self.window.top, height, room);
        // A match first, a selection last: the selection is on top
        // where the two overlap, whole even where it begins inside a
        // match.
        let mut spans: Vec<window::Span> =
            marks.into_iter().map(span(MATCH)).collect();
        spans.extend(selected.into_iter().map(span(SELECTION)));
        let top = self.line_at(self.window.top).unwrap_or(0) + self.origin();
        let top = if self.window.view_options.wrap {
            self.window.row_top.unwrap_or(top)
        } else {
            top
        };
        window::View {
            over: self.window.buffer.unwrap_or(NONE),
            top: top as u64,
            cursor: (self.window.cursor + self.origin()) as u64,
            // Insert puts the cursor between chars, as nvim draws it;
            // every other mode is on one.
            shape: if self.mode == Mode::Insert { BAR } else { BLOCK },
            spans,
            status: self.transient(),
        }
    }

    /// The transient word; mode, recording and progress are separate facts.
    fn transient(&self) -> String {
        match self.mode {
            _ if !self.message.is_empty() => self.message.clone(),
            Mode::Command => String::new(),
            _ if self.waiting() || self.found.shown.is_some() => {
                self.count_word()
            }
            _ => String::new(),
        }
    }

    /// The status word: a message, the command line being typed, or
    /// the mode.
    #[must_use]
    pub fn status(&self) -> String {
        let mut status = match self.mode {
            _ if !self.message.is_empty() => self.message.clone(),
            Mode::Command => self.prompt_status(),
            _ if self.waiting() || self.found.shown.is_some() => self.row(),
            Mode::Normal => String::new(),
            Mode::Insert => String::from("-- INSERT --"),
            Mode::Replace => String::from("-- REPLACE --"),
            Mode::Window => String::from("-- WINDOW --"),
            Mode::Visual(Visual::Char) => String::from("-- VISUAL --"),
            Mode::Visual(Visual::Line) => String::from("-- VISUAL LINE --"),
            Mode::Visual(Visual::Block) => String::from("-- VISUAL BLOCK --"),
        };
        let separator = if status.is_empty() { "" } else { " " };
        if let Some(name) = self.macros.recording {
            status.push_str(separator);
            status.push_str("recording @");
            status.push(name.to_ascii_lowercase());
        }
        status
    }
}

/// A byte range of the text as a span of `style`.
fn span(style: u64) -> impl Fn((usize, usize)) -> window::Span {
    move |(from, to)| window::Span { from: from as u64, to: to as u64, style }
}

const fn is_digit(key: Key) -> bool {
    matches!(key, Key::Char('0'..='9'))
}

/// The place a locator names: the line, and the column where it holds
/// one, both counted from 1, plus the end of a linewise range.
/// Both ends must be positions, so `12-zz` is refused.
fn placed(locator: &str) -> Option<(usize, Option<usize>, Option<usize>)> {
    let (from, to) = match locator.split_once('-') {
        Some((from, to)) => (from, Some(to)),
        None => (locator, None),
    };
    let at = numbered(from)?;
    let last = match to {
        Some(to) => {
            let (end, col) = numbered(to)?;
            (at.1.is_none() && col.is_none()).then_some(end)
        }
        None => None,
    };
    Some((at.0, at.1, last))
}

/// One end of a locator: `LINE`, or `LINE:COL`, digits alone.
fn numbered(text: &str) -> Option<(usize, Option<usize>)> {
    let Some((line, column)) = text.split_once(':') else {
        return Some((text.parse().ok()?, None));
    };
    Some((line.parse().ok()?, Some(column.parse().ok()?)))
}

/// `Moved` when something did.
const fn moved(yes: bool) -> Effect {
    if yes { Effect::Moved } else { Effect::Nothing }
}

/// The edits `effect` made, onto `edits`.
fn collect(edits: &mut Vec<Edit>, effect: Effect) {
    if let Effect::Edits(more) = effect {
        edits.extend(more);
    }
}

/// The edits `effect` made, borrowed and in order.
fn effect_edits(effect: &Effect) -> &[Edit] {
    match effect {
        Effect::Edits(edits) => edits,
        _ => &[],
    }
}

/// `byte`, from before any of `later`'s own edits, carried through
/// them into the coordinates they leave: one past it shifts it by
/// what it put in less what it took; one at or before it moves it to
/// its own start, since whatever stood there did not survive; one
/// that reaches past it leaves it where it is.
fn carried(byte: usize, later: &[Edit]) -> usize {
    later.iter().fold(byte, |b, e| {
        let (at, len) = (counted(e.at), counted(e.len));
        if at + len <= b {
            b + e.text.len() - len
        } else if at <= b {
            at
        } else {
            b
        }
    })
}

/// The narrowest [`Edit`], `at` added to its own start, that turns
/// `old` into `new`: the bytes common at both ends left alone, chars
/// never split. `substitute` rebuilds a whole line to find what
/// changed in it; a mark past the changed bytes must keep its column,
/// which only holds when the edit `moved` and `batch_span` read is
/// this narrow, not the whole line.
pub(crate) fn minimal_edit(
    at: usize,
    old: &str,
    new: &str,
    join: bool,
) -> Edit {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    edited(
        at + prefix,
        old.len() - prefix - suffix,
        String::from(&new[prefix..new.len() - suffix]),
        join,
    )
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use super::{Edit, carried};

    fn edit(at: usize, len: usize, text: &str) -> Edit {
        super::edited(at, len, String::from(text), false)
    }

    #[test]
    fn host_edits_and_insert_positions_preserve_utf8_boundaries() {
        let mut vim = super::Vim::default();
        vim.loaded("λx\n".as_bytes());
        let position = vim.position();
        for (at, len) in [(1, 0), (0, 1), (usize::MAX, 1)] {
            let _ = vim.replace(at, len, String::from("bad"));
            assert_eq!(vim.text(), "λx\n");
        }
        let _ = vim.insert_at(1);
        assert_eq!(vim.position(), position);
        assert_eq!(vim.mode(), super::Mode::Normal);
        let edit = vim.loaded_edit("λy\n".as_bytes()).unwrap();
        assert_eq!((edit.at, edit.len, edit.text.as_str()), (2, 1, "y"));
        let _ = vim.insert_at(2);
        assert_eq!(vim.mode(), super::Mode::Insert);
        assert_eq!(vim.position(), (0, 1));
    }

    #[test]
    fn carried_reads_a_byte_through_one_edit_after_it_three_ways() {
        // An edit that already ended (`reach <= b`) shifts `b` by
        // what it put in less what it took.
        let ended = &[edit(1, 2, "xyz")][..];
        assert_eq!(carried(6, ended), 7, "6 + (3 - 2)");
        // An edit that reaches `b` or starts before it collapses `b`
        // onto its own start: nothing that stood there survived.
        let reaches_it = &[edit(4, 4, "")][..];
        assert_eq!(carried(6, reaches_it), 4, "taken, to that edit's start");
        // An edit that starts after `b` has not reached it yet.
        let not_yet = &[edit(6, 1, "xy")][..];
        assert_eq!(carried(4, not_yet), 4, "ahead of it, left alone");
    }
}
