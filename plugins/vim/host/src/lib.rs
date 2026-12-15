#![no_std]
#![forbid(unsafe_code)]
//! Vim as a Module a Client loads: what the keys asked for, done.
//!
//! The resolver is [`reovim_plugin_vim`], a crate of its own, and
//! this one is its host: it takes the [`Effect`] a key answered and
//! performs it. The boundary is the compiler's own — nothing here can
//! name a field of `Vim`, only the readings the engine offers.
//!
//! ```compile_fail,E0616
//! // The host reads no field of the engine: this does not compile.
//! let engine = reovim_plugin_vim::Vim::default();
//! let _ = engine.message;
//! ```
//!
//! Nor are the host's own handles and paths the engine's to hold: the
//! shell, the root, the working directory, the clipboard's rd, the
//! draft's handle, the file a new Buffer was opened for and the
//! greeting the next stay shows are this crate's own fields, and the
//! engine has no field of any of those names for anyone to reach —
//! one block each, since a block naming eight would fail on the
//! first of them alone.
//!
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().shell;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().root;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().cwd;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().clip;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().dir;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().name;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().h;
//! ```
//! ```compile_fail,E0609
//! let _ = reovim_plugin_vim::Vim::default().greeting;
//! ```
//!
//! The engine is pure: a key becomes an `Effect`, which has
//! already happened to Vim's own copy of the text; here it becomes
//! calls. An edit is a `replace` on the draft `/self/dev/buffers`
//! gave, which costs no wire message and joins the revision the draft
//! holds; undo and redo move the Buffer's head and the text is read
//! back; a save publishes it to its source; a put reads the clipboard
//! rd and a `"+` yank writes it; a quit writes `/self/dev/exit`, and
//! what all of it looks like is the View that ends the frame.
//!
//! Where a revision ends is Vim's to say, in two lines: an edit that
//! does not join the one under way flushes first, and a frame that
//! ends out of insert flushes, unless the stay is already stale. Where
//! the flush answers `Stale` — another Client's run landing in front
//! of this one — nothing is sent again: the draft reads back whole,
//! so an edit it refused is off the screen too, and the row says W12
//! until the next key. Where the Buffer instead has no room for the
//! state the operation would make, the draft takes the server's head
//! back, the row says which operation was refused, and the editor
//! stands: only an answer that is nobody's about this text ends it.
//!
//! The cells served are `view` and Vim's own state. A whole read of
//! `view` is one frame: captured startup lines once, then the keys Vim
//! has not taken; the flush, the rows the region has now; then the
//! View. The rest — the mode, the keys of a command that
//! has not fired, the registers — are made at the read out of what the
//! engine holds, so nothing is stored twice and nothing goes stale. No
//! borrow of the engine outlives an op, so a Driver of Vim's own that
//! a run re-enters finds the state free.

extern crate alloc;

mod clipboard;
mod history_turn;
mod mount;
mod pairs;
mod readback;
mod reload;
mod resolve;
mod saves;
mod tree;
mod write_targets;

mod bdelete;
mod bins;
mod command_tree;
mod commands;
mod diagnostics;
mod directories;
mod display_options;
mod folds;
mod git;
mod grepping;
mod hints;
mod looks;
mod notebook;
mod options_list;
mod output;
mod paging;
mod picking;
mod pointer;
mod prompts;
mod references;
use references::resolve_reference;
mod repl;
mod rows;
mod syntax_folds;
mod tab_commands;
mod view_options;
mod window_commands;
mod windows;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt::Write as _;

use reovim_client_api::chrome::{minibuffer, prompt, regions};
use reovim_client_api::keyboard;
use reovim_client_api::origin::TYPED;
use reovim_client_api::resolver::Input;
use reovim_client_api::windows::{tabs, windows::Focus};
use reovim_client_api::{
    NONE, buffers, draft, open, origin, part, reply, resolver, saving,
};
use reovim_client_region::{Region, Surface, bufferlist, count, drafted};
use reovim_client_sh::{self as sh, Shell};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::path;
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops, progress};
use reovim_search_api::{ENTRY, entries, search};
use reovim_text_api::{history, publish, text};

use reovim_plugin_vim::bins::canonical;
use reovim_plugin_vim::{
    BUDGET, E32, Edit, Effect, Filled, Goto, Key, Mode, Quit, Register, Switch,
    Vim, Want, options,
};

/// How many entries one read of `matches` asks for. The 48 KiB they
/// come to is no multiple of the 64 KiB a local read copies, and
/// needs to be none.
const READ: usize = 2048;

/// How many reads one frame makes for a list nobody waits for, which
/// is `hlsearch`'s. Four slices of 2^14 are 14 to 24 ms.
const READS: usize = 4;

// Stop source admission here. An existing macro tail retains its own BUDGET;
// neither accepted macro keys nor typed keys are truncated to this bound.
const PENDING_INPUTS: usize = 1024;

/// One key a macro or a `.` feeds, as the record spells it: a code,
/// carrying the press of the key that asked for it. The engine reads
/// a `Key` of it at its own entry, and the host reads none.
const fn fed(key: u64, origin: u64, from: &keyboard::Press) -> Input {
    let press = keyboard::Press { key, when: from.when, source: from.source };
    Input { press, origin, released: false }
}

/// A view held open and its `matches` found, as the opener holds
/// them. A failure here closes the handle that holds the view, which
/// is what ends it.
fn holding(ctx: &dyn Calls, view: Rd, want: &Want) -> Result<Sought, Error> {
    let held = ctx.open(view, Rights::READ)?;
    let found = || {
        let rd = cell::resolve(ctx, view, "matches")?;
        let matches = ctx.open(rd, Rights::READ)?;
        Ok::<Sought, Error>(Sought {
            want: want.clone(),
            view,
            held,
            matches,
            at: 0,
            progress: cell::resolve(ctx, view, "progress")?,
        })
    };
    found().inspect_err(|_| {
        let _ = ops::close(ctx, held);
    })
}

/// The view Vim holds ended: `matches`, then the handle whose close
/// ends the view itself.
fn unsought(ctx: &dyn Calls, stay: &Stay) {
    stay.searching.set(NONE);
    let Some(sought) = stay.sought.borrow_mut().take() else { return };
    let _ = ops::close(ctx, sought.matches);
    let _ = ops::close(ctx, sought.held);
}

/// The view read on by `read` bytes.
fn onward(stay: &Stay, read: usize) {
    if let Some(sought) = stay.sought.borrow_mut().as_mut() {
        sought.at += read as u64;
    }
}

/// The view a later key of the same line seeks, over the draft it was
/// opened on: `Invalid` keeps it, its old list still there for the
/// next key; anything else closes it, so the next `Want` opens
/// another the way the first key's did.
fn seeking(
    ctx: &dyn Calls,
    stay: &Stay,
    open: Rd,
    view: Rd,
    want: &Want,
) -> Result<(), Error> {
    let h = ctx.open(open, Rights::WRITE)?;
    let mut calls = ctx;
    let args = search::Seek {
        view,
        pattern: want.pattern.clone(),
        ignorecase: want.ignorecase,
        smartcase: want.smartcase,
        from: want.from,
    };
    let sought = search::Call(&mut calls, h).seek(args);
    ops::close(ctx, h)?;
    match sought {
        Ok(()) => {
            let progress = cell::resolve(ctx, view, "progress")?;
            resought(stay, want, progress);
            stay.searching.set(view);
            Ok(())
        }
        Err(Error::Invalid) => Err(Error::Invalid),
        Err(error) => {
            unsought(ctx, stay);
            Err(error)
        }
    }
}

/// A successful seek's own bookkeeping: the want it was sought for,
/// and the list it started over reset to its own head.
fn resought(stay: &Stay, want: &Want, progress: Rd) {
    if let Some(sought) = stay.sought.borrow_mut().as_mut() {
        sought.want = want.clone();
        sought.progress = progress;
        sought.at = 0;
    }
}

/// What a refusal of the Module's says: the two causes it does not
/// tell apart are the engine's to word.
const fn refused(error: Error) -> Filled {
    match error {
        Error::NoSpace => Filled::Spent,
        _ => Filled::Refused,
    }
}

/// What the row calls the operation an edit going down is, which is
/// what a flush of the draft carries whoever asked for it.
const EDIT: &str = "edit";

/// The Buffer operation `effect` is, as the row names it; `None` for
/// an effect that asks the Buffer nothing, whose every refusal
/// belongs to somebody else and ends the editor.
const fn asked(effect: &Effect) -> Option<&'static str> {
    match effect {
        Effect::Edits(_) => Some(EDIT),
        Effect::Undo => Some("undo"),
        Effect::Redo => Some("redo"),
        Effect::Save(_) | Effect::SaveAs(..) | Effect::SaveAll(_) => {
            Some("write")
        }
        Effect::Reload(_) => Some("reload"),
        _ => None,
    }
}

/// Name a key effect if the host cannot complete it.
const fn key_operation(effect: &Effect) -> &'static str {
    match effect {
        Effect::Command(_) => "command",
        Effect::Quit(Quit::Write) => "ZZ",
        Effect::Quit(Quit::Force) => "ZQ",
        Effect::Quit(_) => "quit",
        Effect::Clipboard(_) => "clipboard read",
        Effect::Search(_) => "search",
        Effect::Window(_) => "window command",
        Effect::Tab(_) => "tab command",
        Effect::Resolve(_) | Effect::Pair(_) => "insert",
        Effect::Recorded(_) | Effect::Fed(_) => "replay",
        Effect::Nothing | Effect::Moved => "motion",
        Effect::Edits(_) => EDIT,
        Effect::Undo => "undo",
        Effect::Redo => "redo",
        Effect::Save(_)
        | Effect::SaveAs(..)
        | Effect::SaveAll(_)
        | Effect::WriteQuit { .. } => "write",
        Effect::Reload(_) | Effect::Open(_) => "edit",
        Effect::Explore(_) => "explore",
        Effect::Switch(_) => "buffer",
        Effect::Close(..) => "bdelete",
        Effect::List => "buffers",
        Effect::GoToPosition => "gd",
        Effect::FileAtCursor => "gF",
        Effect::Cli(_) => "cli",
        Effect::Tree(_) => "syntax motion",
        Effect::Rows(_) | Effect::Page(_) => "screen motion",
        Effect::Goto(_) => "jump",
    }
}

/// What `:q` says to unsaved changes.
const E37: &str = "E37: No write since last change (add ! to override)";
/// What a write says when the file it would make is there already.
const E13: &str = "E13: File exists (add ! to override)";
/// What a write says when the host would not make the file.
const E212: &str = "E212: Can't open file for writing";
const E21: &str = "E21: Cannot make changes, 'modifiable' is off";
/// What a write of part of a draft says when the file it would write
/// is the draft's own and no bang says to take it.
const E140: &str = "E140: Use ! to write partial buffer";
/// What a name whose grammar holds no range says to one.
const E481: &str = "E481: No range allowed";
/// What a `:` line says of an unknown command head.
const E492: &str = "E492: Not an editor command:";
const E788: &str = "E788: Not allowed to edit another buffer now";
/// What `:explore` says to a name that is not on disk: Vim's word for
/// a directory it cannot find, the name as the person typed it.
const E344: &str = "E344: Can't find directory";
/// What `:edit` says to an unusable or unnameable path.
const E345: &str = "E345: Can't find file";
/// What undo and redo say at the ends of the history.
const OLDEST: &str = "Already at oldest change";
const NEWEST: &str = "Already at newest change";

/// The one Driver of this Module: every rd it registers is served by
/// it, its own cells and the output of every run alike.
const DRIVER: DriverId = DriverId(0);

/// Vim at a Client: the engine, which one stay after another is made
/// over, and one stay at the Plugin.
///
/// The engine is not part of a stay: registers, the last search and
/// the rest of what is kept across a restart must outlive it, and the
/// per-Buffer record `left` (lib.rs) keeps outlives it too. `stay` is
/// `None` before the first `start` and while one has failed; a second
/// `Rc` clone of it never outlives an op, so no read finds it held.
#[derive(Default)]
pub struct Editor {
    commands: command_tree::Commands,
    directories: directories::Directories,
    env: reovim_sdk::env::Store,
    vim: RefCell<Vim>,
    file_running: Cell<bool>,
    file_left: Cell<bool>,
    writing: RefCell<Option<saves::Writing>>,
    // The batch owns its final status across synchronous candidate refusals.
    starting_candidate: Cell<bool>,
    clipboard_read: RefCell<Option<(u64, Handle)>>,
    clipboard_writes: RefCell<Vec<Handle>>,
    flush_notice: Cell<Option<(Handle, u64)>>,
    history: RefCell<Option<history_turn::History>>,
    draining: Cell<bool>,
    model_held: Cell<bool>,
    save_state: RefCell<reovim_client_api::saving::State>,
    stay: RefCell<Option<Rc<Stay>>>,
    stays: RefCell<BTreeMap<Rd, Rc<Stay>>>,
    home: Cell<Option<Rd>>,
    window_owner: Cell<Option<Rd>>,
    legacy: RefCell<Option<Rc<Cells>>>,
    legacy_facts: RefCell<BTreeMap<Rd, Vec<u8>>>,
    messages: RefCell<reovim_client_region::messages::Stream>,
    message_seq: Cell<u64>,
    queue: RefCell<VecDeque<Input>>,
    window_changed: Cell<bool>,
    settling_handover: Cell<bool>,
    pointer: Cell<Option<Handle>>,
    previous_tab: Cell<Option<Rd>>,
    recorded: RefCell<Vec<u64>>,
    prompt_open: Cell<bool>,
    prompt_effect: RefCell<Option<Effect>>,
    listing: Cell<Option<u64>>,
    outputs: RefCell<BTreeMap<Rd, output::Output>>,
    delete_command: RefCell<Option<String>>,
    pending_output: RefCell<VecDeque<output::Listing>>,
    picking: RefCell<picking::Picking>,
    grepping: RefCell<grepping::Grepping>,
    hints: RefCell<hints::Hints>,
    unserved: RefCell<alloc::collections::BTreeSet<String>>,
    looks: RefCell<looks::Looks>,
    /// Source-less user drafts created by this Vim and their intended paths.
    draft_names: RefCell<BTreeMap<Rd, String>>,
    // A pending flush can occupy the link needed to ask for a name.
    file_names: RefCell<BTreeMap<Rd, String>>,
    exit_warning: RefCell<Option<String>>,
    spent: Cell<usize>,
    resolver: RefCell<Option<resolve::Resolver>>,
    diagnostic_lookup: Cell<Option<Result<(), Error>>>,
    pair_service: Cell<Option<Rd>>,
    pair_pending: Cell<Option<Rd>>,
    pair_edit: Cell<Option<pairs::Write>>,
    prepared: Cell<bool>,
    resolved_keys: Cell<u64>,
    /// Captured startup lines, taken once at the first Vim frame.
    init: RefCell<Option<String>>,
    initialized: Cell<bool>,
    initializing: Cell<bool>,
    init_held: Cell<bool>,
    startup: Cell<Option<StartupObserver>>,
    repl: RefCell<Option<repl::Repl>>,
    notebooks: RefCell<Vec<notebook::Continuation>>,
    returning: Cell<Option<Rd>>,
    mounted: RefCell<Option<mount::Mounted>>,
    mount_retaining: Cell<Option<Rd>>,
    discard_detached: Cell<bool>,
    /// Where the Client started, under the root: what the announce
    /// says a new file's name by, and nothing else.
    dir: RefCell<String>,
    /// The mirror's own root, where a leading `/` starts, and where
    /// the editor stands, which `:cd` moves: both `None` until the
    /// first `start` has found them.
    root: Cell<Option<Rd>>,
    cwd: Cell<Option<Rd>>,
    home_directory: RefCell<Option<String>>,
    /// Where a line of the shell's typed on the `:` line stands: the
    /// mirror of the directory the Client started in, which `:cd`
    /// moves and `:pwd` says.
    shell: RefCell<Shell>,
    /// `/self/dev/clipboard`, when the Client serves one.
    clip: Cell<Option<Rd>>,
    /// What a stay left for the next one to say in its opening row.
    greeting: RefCell<Option<String>>,
}

/// A source-backed draft, in the Client's listing order.
struct Listed {
    draft: Rd,
    name: String,
    source: Rd,
    path: String,
}

struct PreparedParts {
    h: Handle,
    buffer: Rd,
    cells: Rc<Cells>,
    source: Option<Rd>,
    bytes: Vec<u8>,
    rows: usize,
    ask: open::Ask,
    kept: Option<Kept>,
    prose: bool,
}

struct PreparedStay {
    stay: Rc<Stay>,
    source: Option<Rd>,
    bytes: Vec<u8>,
    rows: usize,
    ask: open::Ask,
    kept: Option<Kept>,
    prose: bool,
}

/// What one stay at the Plugin is: the region this Vim holds for it,
/// the rds registered under its home, and the output of its own runs.
/// Made whole at `start`, once every fallible call it needs has
/// answered, and dropped at `stop`.
struct Stay {
    mounted: Cell<Option<Handle>>,
    modifiable: bool,
    window: Rd,
    home: Rd,
    draft: Rd,
    editable: bool,
    surface: Surface,
    /// The draft this stay is over, READ and WRITE: every read and
    /// write of the Buffer goes through it, and its close is the
    /// stay's end.
    h: Handle,
    /// The file a Buffer over nothing was opened for while there is
    /// no such file: what its first write makes.
    name: Option<String>,
    /// The search Module's own `open`, where this Client serves one:
    /// what a list is opened through. `None` leaves every search
    /// saying so.
    search: Option<Rd>,
    /// The view Vim holds open, and where it has read to.
    sought: RefCell<Option<Sought>>,
    searching: Cell<Rd>,
    /// How many reads of `matches` this frame has made: zeroed at the
    /// head of `framed`, and spent by a key's own `act`, by a wait's
    /// crank and by `wanted` alike, so no frame reads more than
    /// `READS` times however the reads are asked for.
    reads: Cell<usize>,
    tree_busy: Cell<bool>,
    keyboard_pending: Cell<u64>,
    command_line: RefCell<Option<String>>,
    facts: RefCell<Vec<(Rd, Vec<u8>)>>,
    /// The rds under Vim's home, as `start` was answered with them.
    cells: Rc<Cells>,
    fold_content: Cell<u64>,
    fold_published: Cell<Option<u64>>,
    /// Set while the draft is stale: `framed` makes no closing `sync`
    /// then, so W12 is one row until the next key and not every
    /// frame's. False again at the next `start`.
    stale: Cell<bool>,
    /// A file switch leaves the queued input for the following stay.
    leaving: Cell<bool>,
    /// A successful request to replace this stay or leave the editor.
    asked: Cell<bool>,
    /// The init's tool to open once dismissal has restored its file draft.
    tool_after_dismiss: Cell<Option<(Rd, open::Ask)>>,
    /// Discard only after the requested replacement has succeeded.
    discard_on_show: Cell<Option<Discard>>,
}

#[derive(Clone, Copy)]
enum Discard {
    Follow(Rd),
    Source(Rd),
    Delete,
}

/// The view Vim holds over its own draft, as the opener holds it:
/// the key it is of, the view's rd and the handle whose close ends
/// it, the handle `matches` is read through, and how far that has
/// been read.
struct Sought {
    want: Want,
    view: Rd,
    held: Handle,
    matches: Handle,
    at: u64,
    /// The view's own `progress`, which the row's three numbers are
    /// read from after each slice. A read of it cranks nothing.
    progress: Rd,
}

/// What a read of one of Vim's own rds is a read of: the rds `start`
/// registered under Vim's home.
struct Cells {
    view: Rd,
    snapshot: Option<Rd>,
    over: Rd,
    prompt: Rd,
    pick: Rd,
    regions: Rd,
    mode: Rd,
    kind: Rd,
    pending: Rd,
    saving: Rd,
    /// One rd per register that can exist, by its name.
    registers: BTreeMap<Rd, char>,
    /// A line a mark: `NAME LINE COLUMN`, a file mark's followed by
    /// where its source is.
    marks: Rd,
    /// `jumps_listed`'s own rd.
    jumps: Rd,
    recording: Rd,
    /// One rd per option, by its name: a reading of the engine's own
    /// field, `set` being the one writer.
    options: BTreeMap<Rd, &'static reovim_plugin_vim::options::OptionSpec>,
    options_root: Rd,
    folds: Rd,
    /// `/self/vim/keymap`'s own rd.
    keymap: Rd,
    /// `/self/vim/point`'s own rd: `point` with no argument.
    point: Rd,
    /// `/self/vim/search`: the rd of the view Vim holds, or `NONE`.
    search: Rd,
    searching: Rd,
    /// Window-local command names, or the permanent bin on the Plugin home.
    bin: command_tree::Bin,
    insert: Rd,
}

#[derive(Clone, Copy)]
enum BindingTurn {
    Keyboard,
    Interrupted,
    Handover,
}

impl Editor {
    /// Bind bounded startup observations without changing initialization.
    ///
    /// The callback must not perform I/O or call this Editor. It receives
    /// default/user init enter and leave, including error returns.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.observe_startup(Some(|_phase, _enter| {}));
    /// ```
    pub fn observe_startup(&self, observer: Option<fn(&str, bool)>) {
        self.startup.set(observer);
    }
}

impl Editor {
    /// One, which a table gives a Client and a test reads back.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// Startup lines held until this editor's first frame, run only once.
    /// The caller captures the file; this portable Plugin reads no file.
    ///
    /// ```
    /// use reovim_plugin_vim_host::Editor;
    /// let editor = Editor::with_init("set ic\n".into());
    /// let module = editor.booted();
    /// ```
    #[must_use]
    pub fn with_init(text: String) -> Rc<Self> {
        Rc::new(Self { init: RefCell::new(Some(text)), ..Self::default() })
    }

    /// Hold startup for native app assembly; no Plugin operation exposes it.
    /// While held, views render without consuming keys or stepping effects.
    /// No key is consumed before bundled and user init install their bindings.
    /// Release after the first flush, then tick before admitting terminal keys.
    /// Other assemblies keep the default first-view initialization.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.hold_init(true);
    /// // Assemble and flush the initial view, then release and tick.
    /// editor.hold_init(false);
    /// ```
    pub fn hold_init(&self, held: bool) {
        self.init_held.set(held);
    }

    /// Its Module and its one Driver, for a table to give. Every start
    /// is this same Editor's, so the state kept across a restart
    /// outlives every swap of the region.
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: alloc::vec![self.clone()] }
    }

    /// Load the resolver only after the host observes 100 ms without input.
    /// The TUI waits after its first frame; early keys keep Rust decisions.
    /// Only Normal mode with an empty queue may switch. Rigs may prepare
    /// explicitly; queued keys retain their resolver.
    ///
    /// ```ignore
    /// editor.prepare(&host.own());
    /// ```
    pub fn prepare(&self, ctx: &dyn Calls) {
        if self.prepared.get()
            || self.stay.borrow().is_none()
            || !self.queue.borrow().is_empty()
            || self.state().mode != reovim_client_api::mode::NORMAL
        {
            return;
        }
        self.prepared.set(true);
        let resolver = resolve::load(ctx);
        self.vim.borrow_mut().resolve_insert(resolver.is_some());
        self.resolver.replace(resolver);
    }

    fn reset_insert_resolver(&self) {
        self.vim.borrow_mut().resolve_insert(false);
        self.resolver.replace(None);
        self.prepared.set(false);
    }

    /// What the engine holds now, for a test of this crate to judge
    /// what the keys did: ten readings and no engine, so nothing of
    /// the resolver this host happens to hold is in the host's own
    /// api. Each is the engine's own reading, taken and let go inside
    /// the call, no borrow of it outliving an op.
    ///
    /// # Panics
    /// While a frame of its own holds the engine, which no caller of
    /// these can be inside.
    #[must_use]
    pub fn text(&self) -> String {
        String::from(self.vim.borrow().text())
    }

    /// Actual calls to the declared insert resolver across this editor.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert_eq!(editor.resolved_keys(), 0);
    /// ```
    #[must_use]
    pub const fn resolved_keys(&self) -> u64 {
        self.resolved_keys.get()
    }

    /// The cursor, as line and column.
    #[must_use]
    pub fn position(&self) -> (usize, usize) {
        self.vim.borrow().position()
    }

    /// The one record a frame reads: the mode, the keys of a command
    /// under way, and the wait it is under.
    #[must_use]
    pub fn state(&self) -> resolver::State {
        self.vim.borrow().state()
    }

    /// The row's own word.
    #[must_use]
    pub fn status(&self) -> String {
        self.vim.borrow().status()
    }

    /// What the engine says until the next key.
    #[must_use]
    pub fn message(&self) -> String {
        String::from(self.vim.borrow().said())
    }

    /// Whether a deferred operation or its ordered input drain needs turns.
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.vim.borrow().waiting()
            || self.pair_pending.get().is_some()
            || self.stay().is_ok_and(|stay| {
                self.vim.borrow().folds_pending(stay.window).unwrap_or(false)
            })
            || self.history.borrow().is_some()
            || self.draining.get()
    }

    /// Whether the bounded deferred-input owner can accept another key.
    #[must_use]
    pub fn input_room(&self) -> bool {
        self.queue.borrow().len() < PENDING_INPUTS
    }

    /// Which match the cursor is on, of how many, where the list is
    /// whole; `None` while it is not.
    #[must_use]
    pub fn counted(&self) -> Option<(usize, usize)> {
        self.vim.borrow().counted()
    }

    /// The epoch of the list the engine holds.
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.vim.borrow().epoch()
    }

    /// The input the engine took last, kept whole.
    #[must_use]
    pub fn taken(&self) -> Option<Input> {
        self.vim.borrow().taken().cloned()
    }

    /// Whether a macro is feeding keys back in.
    #[must_use]
    pub fn fed(&self) -> bool {
        self.vim.borrow().fed()
    }

    /// What the register a yank or a delete last filled holds.
    #[must_use]
    pub fn register(&self) -> Option<Register> {
        self.vim.borrow().register().cloned()
    }

    /// The current stay, a clone of the `Rc` so no borrow of it
    /// outlives an op; `Closed` before `start` or after `stop`.
    fn stay(&self) -> Result<Rc<Stay>, Error> {
        self.stay.borrow().clone().ok_or(Error::Closed)
    }
}

impl Editor {
    /// A stay at the Plugin: its own `Surface` and state cells,
    /// made once every fallible call this needs has answered, so a
    /// `start` that fails leaves nothing half made and no borrow of
    /// the engine outstanding; the engine is filled only after, and
    /// `announce` alone comes later still.
    ///
    /// A draft of its own over what the region was opened on, read
    /// and written through a handle it keeps, the clipboard found if
    /// there is one, and the text shown from the line it was told to
    /// begin at, or the `Place` this draft kept from its last stay.
    /// The ask's `locator`, where there is one, lands after that
    /// line, so `reovim README.md:12` and `:e README.md:12` are one
    /// door; a locator this view cannot read says so in the row it
    /// opens with.
    /// `dir`, `root`, `cwd`, `shell` and `clip` are kept across every
    /// stay: `root` is `None` only before the very first `start`, so
    /// they are found once there and never again, `:cd` and the
    /// shell's own state living on through every swap since.
    ///
    /// `arrive` (see that field) is taken here first, before any of
    /// this can fail: a `start` that fails after drops it with the
    /// local it became, never `opened`'s to see.
    fn prepare_stay(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        window: Rd,
        origin: Option<Rd>,
    ) -> Result<PreparedStay, Error> {
        let surface = Surface::default();
        let view = surface.start_at(ctx, home, window)?;
        let prepared = self.prepare_parts(ctx, home, origin, &surface, view);
        let PreparedParts {
            h,
            buffer,
            cells,
            source,
            bytes,
            rows,
            ask,
            kept,
            prose,
        } = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = surface.close(ctx);
                return Err(error);
            }
        };
        let stay = Stay {
            mounted: Cell::new(None),
            modifiable: ops::info(ctx, buffer)?.apis.contains(&history::hash()),
            editable: ops::info(ctx, buffer)?.apis.contains(&text::hash()),
            window,
            home,
            draft: buffer,
            surface,
            h,
            name: (!ask.name.is_empty()).then(|| ask.name.clone()),
            search: cell::resolve(ctx, ROOT, "/self/search/open").ok(),
            sought: RefCell::new(None),
            searching: Cell::new(NONE),
            reads: Cell::new(0),
            tree_busy: Cell::new(false),
            keyboard_pending: Cell::new(0),
            command_line: RefCell::default(),
            facts: RefCell::new(Vec::new()),
            cells,
            fold_content: Cell::new(draft::Call(&mut &*ctx, h).generation()?),
            fold_published: Cell::new(None),
            stale: Cell::new(false),
            leaving: Cell::new(false),
            asked: Cell::new(false),
            tool_after_dismiss: Cell::new(None),
            discard_on_show: Cell::new(None),
        };
        let stay = Rc::new(stay);
        match self.mount_hold(ctx, home, buffer) {
            Ok(lease) => stay.mounted.set(lease),
            Err(error) => {
                let _ = Self::discard_stay(ctx, &stay);
                return Err(error);
            }
        }
        Ok(PreparedStay { stay, source, bytes, rows, ask, kept, prose })
    }

    fn create_draft(&self, ctx: &dyn Calls, name: &str) -> Result<Rd, Error> {
        let draft = drafted(ctx, None)?;
        self.draft_names.borrow_mut().insert(draft, String::from(name));
        Ok(draft)
    }

    fn file_prose(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Rd,
    ) -> Result<bool, Error> {
        let name = ops::info(ctx, source)?.name.unwrap_or_default();
        let prose = reovim_client_api::filetypes::prose(&name);
        if self.mounted_file(draft).is_none() {
            self.file_names.borrow_mut().insert(draft, name);
        }
        Ok(prose)
    }

    fn prepare_parts(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        origin: Option<Rd>,
        surface: &Surface,
        view: Rd,
    ) -> Result<PreparedParts, Error> {
        let cells = Rc::new(registered(ctx, home, view, true)?);
        let region = surface.region()?;
        let ask = region.ask(ctx)?;
        let inherited = (ask.target == NONE)
            .then_some(origin)
            .flatten()
            .map(|window| self.vim.borrow().window_view(window))
            .transpose()?
            .map(|view| view.over);
        let held = self
            .returning
            .take()
            .or(inherited)
            .or_else(|| self.repl_draft(&ask.name))
            .or_else(|| local_draft(ctx, ask.target));
        let buffer = match held {
            Some(draft) => draft,
            None if ask.target != NONE => drafted(ctx, Some(ask.target))?,
            None => self.create_draft(ctx, &ask.name)?,
        };
        let source = draft_source(ctx, buffer)?;
        if held.is_none() && source.is_some() {
            self.reopen_file(ctx, buffer)?;
        }
        let prose = if let Some(source) = source {
            self.file_prose(ctx, buffer, source)?
        } else {
            let names = self.draft_names.borrow();
            let name = (!ask.name.is_empty())
                .then_some(ask.name.as_str())
                .or_else(|| names.get(&buffer).map(String::as_str));
            name.is_some_and(reovim_client_api::filetypes::prose)
        };
        let rights = Rights::READ.union(Rights::WRITE);
        let fresh = self.root.get().is_none();
        let kept = fresh.then(|| kept_of(ctx, region)).transpose()?;
        let rows = count(region.size(ctx)?.rows);
        if ops::info(ctx, buffer)?
            .apis
            .contains(&reovim_text_api::pages::hash())
        {
            ctx.report(cells.folds, Flags::READ, &[])?;
        }
        let h = ctx.open(buffer, rights)?;
        let bytes =
            paging::initial(ctx, buffer, h, rows).inspect_err(|_| {
                let _ = ops::close(ctx, h);
            })?;
        Ok(PreparedParts {
            h,
            buffer,
            cells,
            source,
            bytes,
            rows,
            ask,
            kept,
            prose,
        })
    }

    fn install_stay(
        &self,
        ctx: &dyn Calls,
        prepared: PreparedStay,
    ) -> Result<(), Error> {
        let PreparedStay { stay, source, bytes, rows, ask, kept, .. } =
            prepared;
        let window = stay.window;
        let buffer = stay.draft;
        let greeting = self.greeting.borrow_mut().take();
        let arrive = self.vim.borrow_mut().arrival();
        *self.stay.borrow_mut() = Some(stay);
        let mut vim = self.vim.borrow_mut();
        vim.opened(buffer, source, &bytes, rows, ask.line, arrive);
        vim.bind_window(window)?;
        if !ask.locator.is_empty() {
            vim.open_locator(&ask.locator);
        }
        drop(vim);
        self.page_start(ctx, buffer)?;
        if let Some(kept) = kept {
            self.dir.replace(kept.dir);
            self.root.set(Some(kept.root));
            self.cwd.set(Some(kept.cwd));
            let mut shell = kept.shell;
            shell.bind(ctx, self.home.get().ok_or(Error::Closed)?)?;
            self.shell.replace(shell);
            self.clip.set(kept.clip);
        }
        self.vim.borrow_mut().resolve_insert(false);
        self.reset_insert_resolver();
        self.reset_finished_save();
        self.repl_started(ctx, self.home.get().ok_or(Error::Closed)?)?;
        self.looks_started(ctx)?;
        if !self.is_repl() {
            self.announce(ctx)?;
        }
        if let Some(greeting) = greeting {
            // Restore the row. The original refusal was already published.
            let mut vim = self.vim.borrow_mut();
            vim.say(greeting);
            self.message_seq.set(vim.notice().0);
        }
        if self.spent.get() >= BUDGET {
            self.says(&format!("@: stopped after {BUDGET} keys"));
        }
        Ok(())
    }
}

impl Module for Editor {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.start_windows(ctx, home).inspect_err(|_| {
            let _ = self.repl_dispose(ctx);
            let _ = self.mount_closed(ctx);
        })
    }

    /// Before unload, by every door a stay ends by: what belongs to
    /// the Buffer just left is kept for its return, and the stay
    /// itself goes.
    fn stop(&self) {
        *self.looks.borrow_mut() = looks::Looks::default();
        self.pointer.set(None);
        self.writing.borrow_mut().take();
        self.clipboard_read.borrow_mut().take();
        self.clipboard_writes.borrow_mut().clear();
        self.history.borrow_mut().take();
        self.model_held.set(false);
        let mut state = self.save_state.borrow_mut();
        state.phase = "idle".into();
        state.error.clear();
        drop(state);
        self.pair_pending.take();
        self.pair_service.set(None);
        self.prompt_open.set(false);
        self.prompt_effect.borrow_mut().take();
        *self.picking.borrow_mut() = picking::Picking::default();
        self.stays.borrow_mut().clear();
        self.outputs.borrow_mut().clear();
        self.pending_output.borrow_mut().clear();
        self.legacy.borrow_mut().take();
        self.legacy_facts.borrow_mut().clear();
        self.messages
            .replace(reovim_client_region::messages::Stream::default());
        self.message_seq.set(0);
        *self.grepping.borrow_mut() = grepping::Grepping::default();
        self.vim.borrow_mut().leave();
        let leaving = self
            .stay
            .borrow_mut()
            .take()
            .is_some_and(|stay| stay.leaving.get());
        if !leaving {
            self.queue.borrow_mut().clear();
        }
    }
}

impl Driver for Editor {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.window_bin_lookup(ctx, rd, name).into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(self.mount_cookie(rd).unwrap_or_else(|| self.repl_opened(rd)))
    }

    /// A whole read of `view` is one frame: the work at its head, its
    /// bytes to their end. Every other cell is a reading of the state,
    /// made here and kept nowhere, or the output of a run.
    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let rd = Rd(h);
        if let Some(output) = self.outputs.borrow().get(&rd) {
            return Reply::ok(part(output.text.as_bytes(), at, len));
        }
        if let Some(read) = self.messages.borrow().read(rd, at, len) {
            return read.into();
        }
        let Ok((stay, cells)) = self.read_context(rd) else {
            return Reply::err(Error::Closed);
        };
        if cells.snapshot == Some(rd) {
            return self
                .vim
                .borrow()
                .window_view(stay.window)
                .map(|view| part(&encode(&view), at, len))
                .into();
        }
        if rd == cells.insert {
            return Reply::ok(part(resolve::SOURCE.as_bytes(), at, len));
        }
        if rd == cells.view {
            return self.read_view(ctx, &stay, at, len);
        }
        self.held_cells(ctx, &stay, &cells, rd).map_or_else(
            || Reply::err(Error::Unsupported),
            |held| Reply::ok(part(&held, at, len)),
        )
    }

    /// One of Vim's own names run: the rd called on is which name.
    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if let Some(reply) = self.window_api(ctx, Rd(h), api, number, input) {
            return reply.into();
        }
        if api == reovim_client_api::folds::hash() {
            return reovim_client_api::folds::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_client_api::looks::hash() {
            return reovim_client_api::looks::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_sdk::env::env::hash() {
            return reovim_sdk::env::env::dispatch(
                &self.env,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_client_api::saving::hash() {
            return reovim_client_api::saving::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_client_api::chrome::keymap::hash() {
            return reovim_client_api::chrome::keymap::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_client_api::chrome::view_options::hash() {
            return reovim_client_api::chrome::view_options::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_client_api::chrome::pick_owner::hash() {
            return reovim_client_api::chrome::pick_owner::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == reovim_plugin_vim::bins::pick_source::hash() {
            return reovim_plugin_vim::bins::pick_source::dispatch(
                self,
                ctx,
                Rd(h),
                number,
                input,
            )
            .into();
        }
        if api == prompt::hash() {
            return prompt::dispatch(self, ctx, Rd(h), number, input).into();
        }
        if number == 1 {
            return commands::dispatch(self, ctx, Rd(h), input).into();
        }
        Reply::err(Error::Unsupported)
    }

    fn close(&self, ctx: &dyn Calls, cookie: u64) -> Reply<()> {
        if cookie == mount::LEASE {
            return self.mount_closed(ctx).into();
        }
        self.repl_closed(ctx, cookie).into()
    }
}

impl Editor {
    /// What a cell of Vim's state reads, made out of the engine at the
    /// read: the borrow is this statement's, and Vim's own frame has
    /// returned by the time another Plugin asks. `None` for an rd that
    /// is no cell of the state's.
    fn held(&self, ctx: &dyn Calls, stay: &Stay, rd: Rd) -> Option<Vec<u8>> {
        self.held_cells(ctx, stay, &stay.cells, rd)
    }

    fn read_view(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let active = match self.active_context(ctx, stay) {
            Ok(active) => active,
            Err(error) => return Reply::err(error),
        };
        if active && let Err(error) = self.publish_message(ctx) {
            return Reply::err(error);
        }
        stay.surface.read(at, len, || self.context_frame(ctx, stay, active))
    }

    fn context_frame(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        active: bool,
    ) -> Result<Vec<u8>, Error> {
        if active {
            return self.framed(ctx);
        }
        self.prepare_fold_frame(ctx, stay)?;
        self.advance_fold_frame(ctx, stay)?;
        self.pointer_input(ctx)?;
        let mut view = self.vim.borrow().window_view(stay.window)?;
        self.directory_spans(&mut view);
        Ok(encode(&view))
    }

    fn held_cells(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        cells: &Cells,
        rd: Rd,
    ) -> Option<Vec<u8>> {
        if rd == cells.kind {
            return Some(self.window_kind(stay).as_bytes().to_vec());
        }
        if rd == cells.over {
            return Some(encode(&stay.draft));
        }
        if rd == cells.saving {
            return Some(encode(&*self.save_state.borrow()));
        }
        if rd == cells.searching {
            return Some(encode(&stay.searching.get()));
        }
        if rd == cells.search {
            let held = stay.sought.borrow();
            let view = held.as_ref().map_or(NONE, |sought| sought.view);
            return Some(encode(&view));
        }
        let vim = self.vim.borrow();
        if cells.options.get(&rd).is_some_and(|s| s.name == "listchars") {
            return Some(encode(
                &vim.window_options(stay.window).ok()?.listchars,
            ));
        }
        let active = self.stay().ok()?.window == stay.window;
        if rd == cells.pending && !active {
            return Some(Vec::new());
        }
        if rd == cells.pending {
            return crate::folds::pending_word(&vim, stay.window);
        }
        let read = if rd == cells.mode {
            format!(
                "{}\n",
                if active {
                    Mode::of(vim.state().mode).name()
                } else {
                    "normal"
                }
            )
        } else if rd == cells.marks {
            marks_listed(ctx, &vim, stay.window)?
        } else if rd == cells.jumps {
            jumps_listed(ctx, &vim, stay.window)?
        } else if rd == cells.recording {
            vim.recording().map_or_else(String::new, |n| format!("{n}\n"))
        } else if let Some(spec) = cells.options.get(&rd) {
            format!("{}\n", self.option_value(ctx, stay.window, spec).ok()?)
        } else if rd == cells.keymap {
            vim.bindings()
        } else if rd == cells.point {
            self.window_point(ctx, stay, &vim, active).ok()?
        } else {
            vim.stored(*cells.registers.get(&rd)?)
        };
        Some(read.into_bytes())
    }

    /// One frame: every key it has not taken, run; the revision they
    /// made ended where the mode says it is over; the rows the region
    /// has now; the View.
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let origin_window = self.stay()?.window;
        let rows = self.sized(ctx)?;
        self.present_output(ctx)?;
        self.stay()?.reads.set(0);
        self.stay()?.tree_busy.set(false);
        let pairs = cell::resolve(ctx, ROOT, "/self/pairs/resolve").ok();
        self.pair_service.set(pairs);
        self.vim.borrow_mut().pairing(pairs.is_some());
        if self.stay()?.asked.get() && self.vim.borrow().buffer().is_none() {
            return Ok(encode(&self.vim.borrow_mut().view(rows)));
        }
        let stay = self.stay()?;
        self.prepare_fold_frame(ctx, &stay)?;
        self.startup_directory(ctx)?;
        if !self.init_held.get() {
            self.pointer_input(ctx)?;
            self.initialized_input(ctx)?;
        }
        self.fill_picker(ctx);
        self.ensure_prompt(ctx)?;
        self.wanted(ctx)?;
        // The second of the two flushes: an insert session ends at its
        // Esc, and every other edit at the frame that made it. A stay
        // already stale skips it: the row already says W12, and a
        // flush of a draft already known stale would cost a read of
        // it back for nothing.
        // A frame that ends waiting ends no revision either: a run
        // that waits at a search is one revision still, and the edit
        // typed just before it goes down at the landing.
        let state = self.vim.borrow().state();
        let insert =
            matches!(Mode::of(state.mode), Mode::Insert | Mode::Replace);
        if !insert
            && !self.stay()?.stale.get()
            && state.waiting == 0
            && self.pair_pending.get().is_none()
            && self.history.borrow().is_none()
        {
            self.stale(ctx, Some(EDIT), |ctx| self.sync(ctx))?;
        }
        let stay = self.stay()?;
        let generation = draft::Call(&mut &*ctx, stay.h).generation()?;
        self.remember_fold_content(stay.draft, generation);
        self.advance_fold_frame(ctx, &stay)?;
        let same_window = self.stay()?.window == origin_window;
        let mut view = if same_window {
            self.vim.borrow_mut().view(rows)
        } else {
            self.vim.borrow().window_view(origin_window)?
        };
        self.directory_spans(&mut view);
        if same_window
            && state.mode != Mode::Command.code()
            && cell::resolve(ctx, ROOT, "/self/dev/regions/statusline").is_err()
            && cell::resolve(ctx, ROOT, "/self/dev/regions/bufferline").is_err()
        {
            // shortcut: legacy word for hosts without passive bars.
            view.status = self.vim.borrow().status();
        }
        let notices =
            cell::resolve(ctx, ROOT, "/self/dev/regions/notification").is_ok();
        let vim = self.vim.borrow();
        let (seq, _, text) = vim.notice();
        if notices && !text.is_empty() && self.listing.get() != Some(seq) {
            view.status.clear();
        }
        drop(vim);
        if state.mode != Mode::Command.code()
            && self.vim.borrow().notice().2.is_empty()
            && let Some(message) = self.diagnostic_line(ctx, &view)
        {
            view.status = message;
        }
        // Command output can exceed the View's bounded display word.
        view.status.truncate(view.status.floor_char_boundary(4096));
        self.repl_finished(ctx)?;
        self.publish_facts(ctx)?;
        self.publish_message(ctx)?;
        Ok(encode(&view))
    }

    fn startup_commands(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.init.borrow().is_some() {
            self.prepare_directory_init(ctx)?;
        }
        self.defaults(ctx)?;
        let init = self.init.borrow_mut().take();
        if let Some(text) = init {
            self.observed_init(ctx, "vim.user_init", &text)?;
        }
        self.finish_directory_init(ctx)
    }

    fn initialized_input(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.poll_save(ctx)?;
        self.poll_clipboard(ctx)?;
        self.repl_resumed(ctx)?;
        self.startup_commands(ctx)?;
        self.accepted_line(ctx)?;
        self.picked(ctx);
        self.ensure_prompt(ctx)?;
        if !self.stay()?.asked.get() {
            self.take_input(ctx)?;
        }
        self.queued(ctx)?;
        Ok(())
    }

    fn take_input(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stay = self.stay()?;
        let keys = stay.surface.region()?.take_keys(ctx)?;
        if !self.directories.entered.take() && keys.is_empty() {
            return Ok(());
        }
        // Losing the directory must not consume the keys used to leave it.
        if let Err(error) = self.refresh_directory(ctx, None) {
            self.fails(&format!("list directory: {error:?}"));
        }
        stay.keyboard_pending
            .set(stay.keyboard_pending.get() + keys.len() as u64);
        keys.into_iter().try_for_each(|press| self.notebook_input(ctx, press))
    }

    fn publish_message(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let vim = self.vim.borrow();
        let (seq, level, text) = vim.notice();
        if self.message_seq.get() == seq {
            return Ok(());
        }
        let text = String::from(text);
        drop(vim);
        self.message_seq.set(seq);
        if self.listing.get() == Some(seq) {
            return Ok(());
        }
        self.messages.borrow().push(ctx, level, &text)
    }

    fn publish_facts(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.publish_folds(ctx)?;
        self.publish_hints(ctx)?;
        self.publish_options(ctx)?;
        let stay = self.stay()?;
        let c = &stay.cells;
        for rd in [
            c.mode,
            c.kind,
            c.pending,
            c.recording,
            c.search,
            c.searching,
            c.saving,
        ] {
            self.publish_fact(ctx, &stay, rd)?;
        }
        self.publish_legacy(ctx)
    }

    fn publish_fact(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        rd: Rd,
    ) -> Result<bool, Error> {
        let bytes = self.held(ctx, stay, rd).ok_or(Error::Invalid)?;
        let mut facts = stay.facts.borrow_mut();
        let old = facts.iter().find(|(r, _)| *r == rd);
        if old.is_some_and(|(_, old)| *old == bytes) {
            return Ok(false);
        }
        facts.retain(|(r, _)| *r != rd);
        facts.push((rd, bytes));
        drop(facts);
        ctx.changed(rd, reovim_kernel_interface::Kind::Modify)?;
        Ok(true)
    }

    fn defaults(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.initialized.get()
            || cell::resolve(ctx, ROOT, "/self/fipe/exec").is_err()
        {
            return Ok(());
        }
        self.initialized.set(true);
        let script = if cell::resolve(ctx, ROOT, "/self/picker/open").is_ok() {
            concat!(
                include_str!("../init.fipe"),
                include_str!("../picker.fipe")
            )
        } else {
            include_str!("../init.fipe")
        };
        let result = self.observed_init(ctx, "vim.defaults", script);
        self.initialized.set(matches!(result, Ok(true)));
        if !result? {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn observed_init(
        &self,
        ctx: &dyn Calls,
        phase: &str,
        text: &str,
    ) -> Result<bool, Error> {
        startup_observed(self.startup.get(), phase, || self.began(ctx, text))
    }

    /// Check and run one captured unit, retaining the opening message.
    fn began(&self, ctx: &dyn Calls, text: &str) -> Result<bool, Error> {
        let opening = self.vim.borrow_mut().saying();
        self.initializing.set(true);
        let result = self.unit(ctx, "init", text, false);
        self.initializing.set(false);
        self.vim.borrow_mut().say(opening);
        let result = result?;
        for value in &result.values {
            logged_value(ctx, value)?;
        }
        for diagnostic in result.diagnostics.lines() {
            logged_unit(ctx, diagnostic)?;
        }
        if self.file_left.take() {
            let line = result
                .fault
                .split(':')
                .nth(1)
                .and_then(|line| line.parse::<usize>().ok())
                .ok_or(Error::Invalid)?;
            let command = text
                .lines()
                .nth(line.saturating_sub(1))
                .ok_or(Error::Invalid)?
                .trim();
            logged(ctx, 4, &format!("init:{line} {command}: Closed"))?;
        } else if !result.fault.is_empty() {
            logged_unit(ctx, &result.fault)?;
        }
        Ok(result.tier == 0)
    }

    /// Run a key without holding a queue borrow across Driver calls.
    fn step(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if self.stay()?.asked.get()
            || self.save_waiting()
            || self.history.borrow().is_some()
            || self.model_held.get()
        {
            return Ok(false);
        }
        self.notebook_cut(ctx, 0)?;
        if self.fold_input_waits(ctx)? {
            return Ok(false);
        }
        // While a search waits the queue stands: the frame cranks the
        // fill instead, and the keys behind it run in the frame the
        // landing happens in.
        if self.vim.borrow().waiting() {
            return self.waited(ctx);
        }
        if !self.settle_input(ctx, BindingTurn::Keyboard)?
            && !self.run_input(ctx)?
        {
            return Ok(false);
        }
        self.present_output(ctx)?;
        self.picked(ctx);
        self.ensure_prompt(ctx)?;
        self.publish_message(ctx)?;
        self.observe_hints(ctx)?;
        self.tail();
        Ok(true)
    }

    fn settle_input(
        &self,
        ctx: &dyn Calls,
        turn: BindingTurn,
    ) -> Result<bool, Error> {
        let effect = match turn {
            BindingTurn::Interrupted | BindingTurn::Handover => {
                self.vim.borrow_mut().finish_binding()
            }
            BindingTurn::Keyboard
                if self.vim.borrow().binding_deadline().is_none() =>
            {
                return Ok(false);
            }
            BindingTurn::Keyboard => {
                let press =
                    self.queue.borrow().front().map(|i| i.press.clone());
                let when = match &press {
                    Some(press) => press.when,
                    None => clock_now(ctx)?,
                };
                let next = press.and_then(|p| Key::of(p.key));
                self.read_facts(ctx)?;
                self.vim.borrow_mut().settle_binding(when, next)
            }
        };
        let Some(effect) = effect else { return Ok(false) };
        let prior = self.settling_handover.replace(
            self.settling_handover.get()
                || matches!(turn, BindingTurn::Handover),
        );
        let result = self.performed(ctx, effect);
        self.settling_handover.set(prior);
        result.map(|()| true)
    }

    fn run_input(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(queued) = self.queue.borrow_mut().pop_front() else {
            return Ok(false);
        };
        self.observed(&queued);
        if self.vim.borrow().mode() != Mode::Insert
            || !matches!(Key::of(queued.press.key), Some(Key::Char(_)))
        {
            self.pair_clear(ctx);
        }
        let result = if self.routed(ctx, queued.clone())? {
            self.acknowledged(ctx, &queued)?;
            self.perform_prompt(ctx)
        } else if let Some(key) = self.directory_input(&queued) {
            self.acknowledged(ctx, &queued)?;
            self.directory_action(ctx, key)
                .or_else(|e| self.failed_effect(ctx, "explorer", e))
        } else if let Some(action) = self.output_key(&queued)? {
            self.acknowledged(ctx, &queued)?;
            action
                .apply(self, ctx)
                .or_else(|e| self.failed_effect(ctx, "listing command", e))
        } else if let Some(action) = self.repl_key(ctx, &queued)? {
            self.acknowledged(ctx, &queued)?;
            self.vim.borrow_mut().consumed(queued);
            self.stale(ctx, Some(EDIT), |ctx| self.repl_acted(ctx, action))
                .or_else(|e| self.failed_effect(ctx, "REPL command", e))
        } else {
            self.read_facts(ctx)?;
            let effect = self.key(queued.clone());
            self.acknowledged(ctx, &queued)?;
            self.performed(ctx, effect)
        };
        self.vim.borrow_mut().unfed();
        result.map(|()| true)
    }

    /// One turn of a frame while a search waits: the key that ends it,
    /// or one crank of its fill. `false` where the frame has spent its
    /// reads, which is what ends the frame and leaves the rest to the
    /// next one.
    fn waited(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if let Some(cut) = self.interrupting() {
            return self.cut_wait(ctx, cut);
        }
        if self.clipboard_read.borrow().is_some() {
            return Ok(false);
        }
        let row = self.vim.borrow().row_wants();
        if let Some(want) = row {
            return self.row_waited(ctx, &want);
        }
        let tree = self.vim.borrow().tree_wants();
        if tree.is_some() && self.stay()?.tree_busy.get() {
            return Ok(false);
        }
        if let Some(want) = tree {
            self.tree_read(ctx, &want)?;
            self.tail();
            return Ok(true);
        }
        if self.stay()?.reads.get() >= READS {
            return Ok(false);
        }
        let wanted = self.vim.borrow_mut().wants();
        let Some(want) = wanted else { return Ok(false) };
        let effect = self.sought(ctx, &want)?;
        self.performed(ctx, effect)?;
        self.tail();
        Ok(true)
    }

    fn cut_wait(&self, ctx: &dyn Calls, cut: usize) -> Result<bool, Error> {
        if self.notebook_cut(ctx, cut)? {
            return Ok(false);
        }
        // Search cancellation drains through its key, preserving later input.
        self.interrupted_inputs(ctx, cut)?;
        if let Some((_, held)) = self.clipboard_read.borrow_mut().take() {
            ops::shut(ctx, &[held]);
        }
        self.vim.borrow_mut().interrupted();
        self.stay()?.searching.set(NONE);
        self.tail();
        Ok(true)
    }

    /// Where the key that ends a wait stands in the queue: the first
    /// `<C-c>` anywhere in it, or an `<Esc>` that is its front key.
    ///
    /// An `<Esc>` behind another key belongs to that key, `ix<Esc>`
    /// typed while a search waits being an insert at the landing; a
    /// fed one is a key of its run and waits as any other does.
    fn interrupting(&self) -> Option<usize> {
        let queue = self.queue.borrow();
        let typed = |input: &Input, key: Key| {
            input.origin == TYPED && input.press.key == key.code()
        };
        let ctrl_c =
            queue.iter().position(|input| typed(input, Key::Ctrl('c')));
        let esc = queue
            .front()
            .is_some_and(|input| typed(input, Key::Esc))
            .then_some(0);
        ctrl_c.or(esc)
    }

    /// One effect performed as a key's is, with the clipboard after
    /// it; a failure leaves nothing queued behind it.
    fn performed(&self, ctx: &dyn Calls, effect: Effect) -> Result<(), Error> {
        let operation = key_operation(&effect);
        self.finish_effect(ctx, operation, self.act(ctx, effect))
    }

    fn finish_effect(
        &self,
        ctx: &dyn Calls,
        operation: &str,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        if let Err(error) = result {
            return self.failed_effect(ctx, operation, error);
        }
        self.write_clipped(ctx)
            .or_else(|error| self.failed_effect(ctx, "clipboard write", error))
    }

    fn failed_effect(
        &self,
        ctx: &dyn Calls,
        operation: &str,
        error: Error,
    ) -> Result<(), Error> {
        self.clear_inputs(ctx)?;
        self.vim.borrow_mut().unheld();
        self.reloaded(ctx)?;
        self.fails(&format!("{operation}: {error:?}"));
        Ok(())
    }

    /// The tail every key and every crank has: what was let go back at
    /// the queue's front, then the bell or the budget dropping what a
    /// macro fed.
    fn tail(&self) {
        // The hand-off first: each released input carries the origin
        // it was taken with, so the sweep below reads the queue alone
        // and the engine keeps no copy to sweep beside it.
        let released = self.vim.borrow_mut().released();
        let mut queue = self.queue.borrow_mut();
        for input in released.into_iter().rev() {
            queue.push_front(input);
        }
        drop(queue);
        let exhausted = self.spent.get() >= BUDGET;
        if self.vim.borrow_mut().rung() || exhausted {
            self.queue.borrow_mut().retain(|input| input.origin == TYPED);
            self.vim.borrow_mut().cancel();
        }
        if exhausted {
            self.says(&format!("@: stopped after {BUDGET} keys"));
        }
    }

    /// One input, and what the budget makes of its origin: a typed
    /// key zeroes what a replay has spent, every key nobody typed
    /// counts, and a key a prefix let go neither.
    ///
    /// `TYPED` is the one origin that is a person's, so every other
    /// number is charged — `FED`, `REPEAT`, and any the api has not
    /// declared. A key of an unnamed origin is still a key the
    /// editor did not read from a keyboard, and reading it as free
    /// would make the bound false for every number but three.
    ///
    /// The engine sets its own fed context from the origin it takes,
    /// a released key's maker's among them, and it stands there until
    /// the whole effect of this input has been performed.
    fn key(&self, input: Input) -> Effect {
        self.vim.borrow_mut().key(input)
    }

    fn charged(&self, input: &Input) {
        match input.origin {
            // The input this key came back from was counted, or
            // zeroed, already.
            _ if input.released => {}
            TYPED => self.spent.set(0),
            _ => self.spent.set(self.spent.get() + 1),
        }
    }

    fn resolving(&self, ctx: &dyn Calls, input: &Input) -> Result<(), Error> {
        let resolver = self.resolver.borrow().clone();
        let Some(resolver) = resolver else { return Ok(()) };
        self.resolved_keys.set(self.resolved_keys.get() + 1);
        let outcome = resolver
            .call(ctx, input)
            .unwrap_or(reovim_client_api::resolver::Outcome::Nothing);
        let effect = self.vim.borrow_mut().resolved(outcome);
        self.act(ctx, effect)
    }

    /// Keep only the fed prefix the remaining budget can reach, plus a
    /// sentinel. Typed input is never cancelled by a replay's bound.
    ///
    /// `repeat` is whether these are the keys `.` answered, which run
    /// as a repeat's: the queue carries that as far as `Vim::fed`, so
    /// a `.` inside `@a` ends where its own keys end.
    fn replayed(&self, mut keys: Vec<u64>, repeat: bool) {
        let capacity = (BUDGET + 1).saturating_sub(self.spent.get());
        keys.truncate(capacity);
        let mut spare = capacity - keys.len();
        // The press of the key that made them, which the engine holds
        // as the input it is running: the `@a` or the `.`, so the
        // host invents no keyboard for what it feeds.
        let Some(maker) = self.vim.borrow().taken().cloned() else { return };
        let origin = if repeat { origin::REPEAT } else { origin::FED };
        let mut queue = self.queue.borrow_mut();
        queue.retain(|input| {
            // A released key charges nothing, so the bound it was
            // charged under is already spent on the key it came from;
            // every other key nobody typed is one this bound holds,
            // as [`Self::key`] charges it.
            let fed = !input.released && input.origin != TYPED;
            let keep = !fed || spare != 0;
            spare = spare.saturating_sub(usize::from(fed));
            keep
        });
        for key in keys.into_iter().rev() {
            queue.push_front(fed(key, origin, &maker.press));
        }
    }

    /// The draft flushed: what it holds goes down as one revision, or
    /// `Stale` where the server refused it — read by [`Self::stale`],
    /// the one place that answer is read.
    fn sync(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let h = self.handle()?;
        let mut call = draft::Call(&mut ctx, h);
        let before = call.generation()?;
        let sent = call.sync();
        if sent == Err(Error::NoSpace) && call.status()?.pending {
            return Ok(());
        }
        sent?;
        self.flush_message(h, &call.status()?);
        let after = call.generation()?;
        if after != before {
            self.canonical(ctx, h, before, after)?;
        }
        Ok(())
    }

    fn flush_message(&self, h: Handle, status: &draft::Status) {
        if status.message.is_empty() || status.notice == 0 {
            return;
        }
        let notice = (h, status.notice);
        if self.flush_notice.get() == Some(notice) {
            return;
        }
        self.flush_notice.set(Some(notice));
        self.says(&status.message);
    }

    /// Every `Err` `done` may answer that the editor stands after,
    /// caught in one place.
    ///
    /// `Stale` — another Client's run landing in front of this one —
    /// is the draft read back whole, so an edit it refused is off the
    /// screen too; W12 said until the next key; the stay marked so
    /// `framed`'s own closing `sync` says it once and not every
    /// frame's.
    ///
    /// `asked` names the Buffer operation `done` is, where it is one.
    /// `NoSpace` there is the Buffer with no room for the state that
    /// operation would make, which is a word the editor stands after:
    /// [`Self::balked`]. Other failures return to the calling command.
    fn stale(
        &self,
        ctx: &dyn Calls,
        asked: Option<&str>,
        done: impl FnOnce(&dyn Calls) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let error = match done(ctx) {
            Err(error) => error,
            other => return other,
        };
        if self.pair_edit.get().is_some()
            && matches!(
                error,
                Error::Stale | Error::Invalid | Error::Denied | Error::NoSpace
            )
        {
            self.reloaded(ctx)?;
            self.says("Pair edit refused; accepted text retained");
            return Ok(());
        }
        if error == Error::Busy && self.wait_for_model(ctx)? {
            return Ok(());
        }
        if error == Error::Denied && !self.stay()?.modifiable {
            self.reloaded(ctx)?;
            self.fails(E21);
            self.clear_inputs(ctx)?;
            return Ok(());
        }
        if error == Error::Stale {
            self.reloaded(ctx)?;
            self.warn_stale(ctx, None)?;
            self.stay()?.stale.set(true);
            return Ok(());
        }
        if asked == Some(EDIT)
            && matches!(error, Error::Invalid | Error::Denied)
        {
            self.reload(ctx, true)?;
            self.refused_edit(error)?;
            self.clear_inputs(ctx)?;
            return Ok(());
        }
        let Some(what) = asked.filter(|_| error == Error::NoSpace) else {
            return Err(error);
        };
        self.balked(ctx, what)
    }

    fn refused_edit(&self, error: Error) -> Result<(), Error> {
        if error == Error::Invalid && self.stay()?.mounted.get().is_some() {
            self.fails("Edit refused: cannot change this part of the view");
        } else {
            self.fails(&format!("E: edit refused: {error:?}"));
        }
        Ok(())
    }

    fn keeps_pending(&self, mut ctx: &dyn Calls) -> Result<bool, Error> {
        let status = draft::Call(&mut ctx, self.handle()?).status()?;
        Ok(status.pending || status.uncertain || !status.error.is_empty())
    }

    /// An owned pending draft retains accepted local bytes. A synchronous
    /// refusal takes the server head. The resolver reports the refusal and
    /// ends its replay without repeating accepted edits.
    fn balked(&self, ctx: &dyn Calls, what: &str) -> Result<(), Error> {
        if self.keeps_pending(ctx)? {
            self.reloaded(ctx)?;
        } else {
            self.reload(ctx, true)?;
        }
        let answer = resolver::Reply {
            continuation: 0,
            kind: reply::REFUSED,
            text: String::from(what),
            error: Error::NoSpace as u64,
        };
        let effect = self.vim.borrow_mut().reply(&answer);
        self.act(ctx, effect)?;
        self.clear_inputs(ctx)?;
        Ok(())
    }

    /// The draft read whole into the engine: what a flush that moved
    /// the bytes and a walk of the history both end with.
    fn reloaded(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.pair_clear(ctx);
        if self.page_reload(ctx)? {
            return Ok(());
        }
        let bytes = ops::whole(ctx, self.handle()?)?;
        let edit = self.vim.borrow_mut().loaded_edit(&bytes);
        if let Some(edit) = edit {
            self.repl_moved(&edit);
        }
        Ok(())
    }

    /// The rows the bound window's Size declares.
    fn sized(&self, ctx: &dyn Calls) -> Result<usize, Error> {
        let size = self.stay()?.surface.region()?.size(ctx)?;
        let rows = count(size.rows);
        self.vim.borrow_mut().resized(rows, count(size.cols));
        self.page_resize(ctx)?;
        Ok(rows)
    }

    /// The Buffer `start` opened; `Closed` before it has.
    fn handle(&self) -> Result<Handle, Error> {
        Ok(self.stay()?.h)
    }

    /// `message` until the next key.
    fn says(&self, message: &str) {
        self.vim.borrow_mut().say(String::from(message));
    }

    /// A refused operation ends every pending replay.
    fn fails(&self, message: &str) {
        self.vim.borrow_mut().error(message);
    }

    /// What `effect` asks of the Client, every answer the editor
    /// stands after caught in [`Self::stale`].
    fn act(&self, ctx: &dyn Calls, effect: Effect) -> Result<(), Error> {
        if let Err(error) = self.yank_flash(ctx) {
            self.looks.borrow_mut().clear_flash();
            let _ = logged(ctx, 7, &format!("yank flash: {error:?}"));
        }
        if matches!(effect, Effect::Save(_) | Effect::SaveAs(_, _))
            && !self.repl_writable()
        {
            return Ok(());
        }
        let asked = asked(&effect);
        if (!self.stay()?.modifiable
            && matches!(asked, Some(EDIT | "undo" | "redo" | "write")))
            || (!self.stay()?.editable && asked == Some(EDIT))
        {
            self.reloaded(ctx)?;
            self.fails(E21);
            self.clear_inputs(ctx)?;
            return Ok(());
        }
        let changing_buffer = self.settling_handover.get()
            && matches!(
                effect,
                Effect::Switch(..) | Effect::Open(_) | Effect::Close(_, _)
            );
        let result = self.stale(ctx, asked, |ctx| match effect {
            Effect::Window(command) => self.window_command(ctx, &command),
            Effect::Tab(command) => self.tab_command(ctx, &command),
            Effect::Nothing | Effect::Moved => Ok(()),
            Effect::Resolve(input) => self.resolving(ctx, &input),
            Effect::Pair(scalar) => self.pair_key(ctx, scalar),
            Effect::Recorded(name) => {
                let mut recorded = self.recorded.borrow_mut();
                recorded.pop();
                self.vim.borrow_mut().recorded_keys(name, &recorded);
                recorded.clear();
                Ok(())
            }
            Effect::Fed(fed) => {
                self.replayed(fed.keys, fed.repeat);
                Ok(())
            }
            Effect::Edits(edits) => self.send_each(ctx, edits),
            Effect::Undo => self.walk(ctx, true),
            Effect::Redo => self.walk(ctx, false),
            Effect::Save(bang) => self.start_write(ctx, bang).map(|_| ()),
            Effect::SaveAs(name, bang) => {
                self.start_write_as(ctx, &name, bang).map(|_| ())
            }
            Effect::Clipboard(continuation) => self.pasting(ctx, continuation),
            Effect::Search(want) => self.searching(ctx, want),
            Effect::Tree(want) => self.tree_read(ctx, &want),
            Effect::Rows(want) => self.row_read(ctx, &want),
            Effect::Page(want) => self.page_read(ctx, &want),
            Effect::WriteQuit { path, bang, only_changed } => {
                self.write_quit(ctx, &path, bang, only_changed)
            }
            Effect::Quit(how) => self.quit(ctx, how),
            Effect::Switch(to) => self.switched(ctx, to, false),
            Effect::Close(name, bang) => self.closed(ctx, &name, bang),
            Effect::List => self.list(ctx),
            Effect::SaveAll(bang) => self.save_all(ctx, bang).map(drop),
            Effect::Explore(open) => {
                let name = (!open.path.is_empty()).then_some(open.path);
                self.explore(ctx, name.as_deref(), open.bang)
            }
            Effect::GoToPosition => self.go_to_position(ctx, false),
            Effect::FileAtCursor => self.go_to_position(ctx, true),
            Effect::Open(open) => self.edited(ctx, &open.path, open.bang),
            Effect::Reload(bang) => self.edit_current(ctx, bang),
            Effect::Command(command) => self.run_line(ctx, &command.line, true),
            Effect::Cli(bang) => self.cli(ctx, bang),
            // The empty name, as `edited` uses: the Client's table
            // answers by the rd's shape, there being no second Vim to
            // ask for by name; see `arrive` for the rest.
            Effect::Goto(goto) => self.arriving(ctx, goto),
        });
        if result == Err(Error::Busy) && changing_buffer {
            self.fails(E788);
            return Ok(());
        }
        result
    }

    /// The bridge: the view `want` names, read until the engine is
    /// answered. Every wait ends inside the turn that began it, the
    /// motion running again through `matched` each time.
    fn searching(&self, ctx: &dyn Calls, mut want: Want) -> Result<(), Error> {
        loop {
            match self.sought(ctx, &want)? {
                Effect::Search(next) => want = next,
                effect => return self.act(ctx, effect),
            }
        }
    }

    /// One turn of it: the view for `want`, one read of its
    /// `matches`, and the `Effect` the engine made of what came back.
    ///
    /// Every failure is answered to the engine before it goes up, so
    /// no wait outlives it.
    fn sought(&self, ctx: &dyn Calls, want: &Want) -> Result<Effect, Error> {
        let stay = self.stay()?;
        // The frame's own bound: with none left this reads nothing,
        // hands nothing to the engine and answers nothing, which ends
        // the loop above and leaves the rest to the next frame.
        let made = stay.reads.get();
        if made >= READS {
            return Ok(Effect::Nothing);
        }
        stay.reads.set(made + 1);
        let Some(open) = stay.search else {
            return Ok(self.answered(want.epoch, &[], Filled::Absent));
        };
        let Err(error) = self.viewing(ctx, &stay, open, want) else {
            return self.reading(ctx, &stay, want.epoch);
        };
        let filled = refused(error);
        let effect = self.answered(want.epoch, &[], filled);
        // `open`'s own two causes are the engine's to word; anything
        // else goes up, the wait already ended.
        let its_own = filled == Filled::Spent || error == Error::Invalid;
        if its_own { Ok(effect) } else { Err(error) }
    }

    /// The view Vim holds, for `want`: the one it has where that is
    /// this key's and this epoch's, sought again where it is not but
    /// there is one already, else opened fresh over the draft.
    fn viewing(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        open: Rd,
        want: &Want,
    ) -> Result<(), Error> {
        if stay.sought.borrow().as_ref().is_some_and(|s| s.want == *want) {
            return Ok(());
        }
        let view = stay.sought.borrow().as_ref().map(|sought| sought.view);
        view.map_or_else(
            || self.viewed(ctx, stay, open, want),
            |view| seeking(ctx, stay, open, view, want),
        )
    }

    /// The view a line's first key opens, one Want's own: `open`
    /// called fresh over the draft, as `viewing` calls it where there
    /// is no view already held to seek instead.
    fn viewed(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        open: Rd,
        want: &Want,
    ) -> Result<(), Error> {
        let source = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let h = ctx.open(open, Rights::WRITE)?;
        let mut calls = ctx;
        let args = search::Open {
            source,
            pattern: want.pattern.clone(),
            ignorecase: want.ignorecase,
            smartcase: want.smartcase,
            from: want.from,
        };
        let opened = search::Call(&mut calls, h).open(args);
        ops::close(ctx, h)?;
        let view = opened?;
        *stay.sought.borrow_mut() = Some(holding(ctx, view, want)?);
        stay.searching.set(view);
        Ok(())
    }

    /// One read of `matches` on from where the last one ended:
    /// entries are `More`, the empty read `Whole`, `Busy` more with
    /// none. A slice that failed left what it found behind it, so a
    /// read at the same place hands those on with the cause.
    fn reading(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        epoch: u64,
    ) -> Result<Effect, Error> {
        let (h, at, progress) = {
            let held = stay.sought.borrow();
            let sought = held.as_ref().ok_or(Error::Closed)?;
            (sought.matches, sought.at, sought.progress)
        };
        let len = u32::try_from(READ * ENTRY).unwrap_or(u32::MAX);
        let (found, filled) = match ops::read(ctx, h, at, len) {
            Ok(bytes) if bytes.is_empty() => (Vec::new(), Filled::Whole),
            Ok(bytes) => {
                onward(stay, bytes.len());
                (entries(&bytes), Filled::More)
            }
            Err(Error::Busy) => (Vec::new(), Filled::More),
            Err(error @ (Error::NoSpace | Error::Invalid)) => {
                let kept = ops::read(ctx, h, at, len).unwrap_or_default();
                onward(stay, kept.len());
                (entries(&kept), refused(error))
            }
            Err(error) => {
                self.answered(epoch, &[], Filled::Refused);
                return Err(error);
            }
        };
        // The row's three numbers, while there is more to come. Both
        // reads are of a local rd and crank nothing.
        if filled == Filled::More {
            self.told(ctx, progress)?;
        } else {
            stay.searching.set(NONE);
        }
        Ok(self.answered(epoch, &found, filled))
    }

    /// How far the fill has gone, for the row: the two numbers the
    /// view's `progress` holds, and what its own stamps make of them.
    /// A Host with no clock stamps one time for both, and there is no
    /// measure of what is left there.
    fn told(&self, ctx: &dyn Calls, progress: Rd) -> Result<(), Error> {
        let found = progress::read(ctx, progress)?;
        let info = ops::info(ctx, progress)?;
        let measured = info.mtime != info.ctime;
        let eta = measured.then(|| progress::eta(&info, &found)).flatten();
        self.vim.borrow_mut().filling(found.done, found.total, eta);
        Ok(())
    }

    /// What the engine made of one read: the matches themselves,
    /// through the search's own door, for the list the epoch names.
    /// Nothing of a match is declared — the resolver's contract holds
    /// no offset and no length — so the Module's own record is what
    /// crosses.
    fn answered(
        &self,
        epoch: u64,
        found: &[search::Match],
        filled: Filled,
    ) -> Effect {
        self.vim.borrow_mut().matched(epoch, found, filled)
    }

    /// What a frame wants once its keys have run: the view of an
    /// epoch that has gone closed, and the list `hlsearch` shows
    /// read on at most `READS` times.
    fn wanted(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stay = self.stay()?;
        let epoch = self.vim.borrow().epoch();
        let gone = stay
            .sought
            .borrow()
            .as_ref()
            .is_some_and(|sought| sought.want.epoch != epoch);
        if gone {
            unsought(ctx, &stay);
        }
        while self.filling(ctx)? {}
        Ok(())
    }

    /// One read for the list `hlsearch` shows, `false` where a frame
    /// wants none: the marks are off, the list is as full as it will
    /// get, or `:noh` hid it.
    fn filling(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if self.stay()?.reads.get() >= READS {
            return Ok(false);
        }
        let wanted = self.vim.borrow_mut().wants();
        let Some(want) = wanted else { return Ok(false) };
        let effect = self.sought(ctx, &want)?;
        self.act(ctx, effect)?;
        Ok(true)
    }

    /// `Effect::Goto`'s own arm, apart for clippy's nesting bound. A
    /// refused ask sets `arrive` nothing, so there is nothing here for
    /// a later, unrelated `leave` to mistake for one.
    fn arriving(&self, ctx: &dyn Calls, goto: Goto) -> Result<(), Error> {
        if self.shown(ctx, goto.over, "", false, "", "")? {
            self.vim.borrow_mut().arrive_at(goto);
        }
        Ok(())
    }

    /// Perform a declared command's effect and return its status message.
    /// The engine borrow ends before the effect can call back into the host.
    ///
    /// # Errors
    /// Effect and publication errors go to the command dispatcher, which
    /// reports the command name and cause to the caller.
    pub(crate) fn did(
        &self,
        ctx: &dyn Calls,
        made: impl FnOnce(&mut Vim) -> Effect,
    ) -> Result<String, Error> {
        let effect = self.vim.borrow_mut().ran(made);
        self.act(ctx, effect)?;
        self.publish_hints(ctx)?;
        self.publish_options(ctx)?;
        Ok(self.vim.borrow_mut().saying())
    }

    /// The file the Buffer is over as a path of the person's:
    /// absolute under the mirror's root, or from where the editor
    /// stands under `relative`. `None` for a Buffer over nothing.
    fn wherever(
        &self,
        ctx: &dyn Calls,
        relative: bool,
    ) -> Result<Option<String>, Error> {
        self.where_source(
            ctx,
            relative,
            self.vim.borrow().source(),
            self.stay()?.name.as_deref(),
        )
    }

    fn where_source(
        &self,
        ctx: &dyn Calls,
        relative: bool,
        source: Option<Rd>,
        name: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let (root, cwd) =
            (self.root.get().unwrap_or(ROOT), self.cwd.get().unwrap_or(ROOT));
        let root = ops::where_is(ctx, root)?;
        let under = |rd| -> Result<String, Error> {
            let at = ops::where_is(ctx, rd)?;
            let rest = at.strip_prefix(&root).unwrap_or(&at);
            Ok(rooted(rest.trim_start_matches('/')))
        };
        let path = match (source, name) {
            (Some(source), _) => under(source)?,
            (None, Some(name)) => rooted(name),
            (None, None) => return Ok(None),
        };
        if !relative {
            return Ok(Some(path));
        }
        Ok(Some(from_dir(&under(cwd)?, &path)))
    }

    /// Retire a completed selection; a save job retains its remaining lines.
    fn global_lines(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut result = self.global_step(ctx);
        while result == Ok(true) && self.writing.borrow().is_none() {
            result = self.global_step(ctx);
        }
        if result == Ok(true)
            && let Some(write) = self.writing.borrow_mut().as_mut()
        {
            write.global = true;
            return Ok(());
        }
        let result = result.map(|_| ());
        self.vim.borrow_mut().unpicked();
        if result.is_err() {
            self.reloaded(ctx)?;
        }
        result
    }

    /// No borrow is held while a line calls back through the tree. A
    /// line that rang, or asked the region away, is the run's last.
    fn global_step(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let next = self.vim.borrow_mut().next_marked();
        let Some(effect) = next else { return Ok(false) };
        match effect {
            Effect::Command(command) => self.ex_command(ctx, &command.line)?,
            effect => self.act(ctx, effect)?,
        }
        Ok(!self.vim.borrow().ringing() && !self.stay()?.asked.get())
    }

    /// The full name `token` stands for, an exact lookup under Vim's
    /// own `bin` and [`canonical`] over it: `None` for an empty token
    /// and for one that names nothing there, which is the line the
    /// shell is handed to run, and to complete over PATH, as any
    /// other.
    ///
    /// Completion offers the canonical spelling of each Vim command.
    ///
    /// No prefix is read here or anywhere in the host: `token` is
    /// already whole, one abbreviation among [`abbreviated`]'s own or
    /// a full name, and the shell's own lookup under `bin` is exact.
    fn vims_own<'a>(
        &self,
        ctx: &dyn Calls,
        token: &'a str,
    ) -> Result<Option<&'a str>, Error> {
        if token.is_empty() {
            return Ok(None);
        }
        if ops::lookup(ctx, self.command_bin()?, token).is_err() {
            return Ok(None);
        }
        Ok(Some(canonical(token)))
    }

    /// `edit` into the revision the draft holds. The first of the two
    /// flushes: one that does not join ends the revision that was
    /// there, whatever made it.
    fn send(&self, mut ctx: &dyn Calls, edit: Edit) -> Result<(), Error> {
        let moved = self.is_repl().then(|| edit.clone());
        let Edit { at, len, text, join } = edit;
        if !join {
            self.sync(ctx)?;
        }
        let edit = text::Edit { at, len, text };
        if let Some(write) = self.pair_edit.get() {
            self.pair_send(ctx, edit, write)?;
        } else {
            text::Call(&mut ctx, self.handle()?).replace(edit)?;
        }
        if let Some(moved) = moved {
            self.repl_moved(&moved);
        }
        Ok(())
    }

    /// Those edits, in order, as a repeat replayed them.
    fn send_each(
        &self,
        ctx: &dyn Calls,
        edits: Vec<Edit>,
    ) -> Result<(), Error> {
        for edit in edits {
            self.send(ctx, edit)?;
        }
        Ok(())
    }

    /// Head one revision back or on, the text read again after it; the
    /// end of the history is a message.
    fn walk(&self, ctx: &dyn Calls, back: bool) -> Result<(), Error> {
        self.start_history(ctx, back)
    }

    /// A Buffer over nothing that was opened for a file says so on
    /// the first frame, as nvim does; the directory it is to go in is
    /// not there either when it says `[New DIRECTORY]`.
    fn announce(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.current_directory().is_some() {
            return Ok(());
        }
        let name = self.stay()?.name.clone();
        let Some(name) = name else { return Ok(()) };
        let dir = self.dir.borrow().clone();
        // The ask's name is under the mirror's own root, wherever the
        // editor stands, so it is read from there.
        let at = rooted(name.rsplit_once('/').map_or("", |(at, _)| at));
        let word =
            if self.directory(ctx, &at)? { "[New]" } else { "[New DIRECTORY]" };
        let said = as_given(&dir, &name);
        self.vim.borrow_mut().say(format!("\"{said}\" {word}"));
        Ok(())
    }

    /// `:{range}w PATH`: `text`, the lines an address named, written
    /// to that file and nothing else, `PATH` resolved where `:w NAME`
    /// resolves it. The draft is not published and no edit is sent,
    /// so its source, its history and its modified flag stand exactly
    /// as they were — a ranged write is not a save, which is what
    /// nvim leaves behind.
    pub(crate) fn lines_to(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
        text: String,
    ) -> Result<(), Error> {
        let Some(dest) = self.admitted(ctx, path, bang) else {
            return Ok(());
        };
        let source = self.vim.borrow().source();
        if let Some(rd) = source
            && dest == write_targets::Destination::Existing(rd)
        {
            return self.lines_over(ctx, bang, text);
        }
        self.copy_bytes(ctx, path, dest, text.into_bytes()).map(drop)
    }

    /// `:{range}w!` with no path: those same lines over the draft's
    /// own file, which is where nvim puts them and which only the
    /// bang allows (E140 otherwise, said by the run). A Buffer over
    /// nothing writes the file it was opened for and has no file name
    /// without one, as [`Self::start_write`] has it.
    pub(crate) fn lines_over(
        &self,
        ctx: &dyn Calls,
        bang: bool,
        text: String,
    ) -> Result<(), Error> {
        let source = self.vim.borrow().source();
        if !bang && source.is_some() {
            self.fails(E140);
            return Ok(());
        }
        if let Some(source) = source {
            return self.start_bytes(ctx, source, text.into_bytes()).map(drop);
        }
        let Some(name) = self.stay()?.name.clone() else {
            self.fails(E32);
            return Ok(());
        };
        self.lines_to(ctx, &rooted(&name), bang, text)
    }

    /// The newline `fixendofline` writes at the end of a last line
    /// that has none, before the write itself.
    fn fixing(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        if !needs_eol(self.vim.borrow().text().as_bytes()) {
            return Ok(());
        }
        let stay = self.stay()?;
        let edit = self.vim.borrow_mut().fixed_eol().ok_or(Error::Invalid)?;
        if self.vim.borrow().source().is_none()
            || self.is_repl()
            || !ops::info(ctx, stay.draft)?
                .apis
                .contains(&reovim_client_api::outside::hash())
        {
            return self.send(ctx, edit);
        }
        self.sync(ctx)?;
        reovim_client_api::outside::Call(&mut ctx, stay.h).finish_line(edit.at)
    }

    /// Check this draft, then the remaining user drafts before exit.
    /// A forced quit can abandon this draft when following another edit.
    fn quit(&self, ctx: &dyn Calls, how: Quit) -> Result<(), Error> {
        // A binding or script can dispatch without the typed-key queue.
        if matches!(how, Quit::Force | Quit::All(true) | Quit::Abort)
            && let Some(write) = self.writing.borrow_mut().as_mut()
        {
            write.quit = Some(how);
            return Ok(());
        }
        match how {
            Quit::Abort => return self.ended(ctx, 1),
            Quit::All(true) => return self.discard_all(ctx),
            Quit::Write => return self.write_quit(ctx, "", false, true),
            Quit::WriteAll(bang) => return self.quit_written_all(ctx, bang),
            _ => {}
        }
        if matches!(how, Quit::Ask | Quit::Force)
            && !self.active_context(ctx, self.stay()?.as_ref())?
        {
            return Err(Error::Stale);
        }
        if how == Quit::Force && self.quit_pending(ctx)? {
            return Ok(());
        }
        if matches!(how, Quit::Ask | Quit::Force)
            && (self.close_listing(ctx)?
                || self.close_split(ctx, how == Quit::Force)?)
        {
            return Ok(());
        }
        if matches!(how, Quit::Ask | Quit::All(false)) && self.unsaved(ctx)? {
            self.fails(E37);
            return Ok(());
        }
        if let Some(writing) = self.writing.borrow_mut().as_mut() {
            writing.quit = Some(how);
            return Ok(());
        }
        if self.guard_quit(ctx, how)? {
            return Ok(());
        }
        if how == Quit::Force && self.unsaved(ctx)? {
            self.discard_at_exit(ctx, self.stay()?.draft)?;
        }
        self.ended(ctx, 0)
    }

    fn quit_written_all(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        if !self.save_all(ctx, bang)? {
            return Ok(());
        }
        if let Some(writing) = self.writing.borrow_mut().as_mut() {
            writing.quit = Some(Quit::WriteAll(bang));
            return Ok(());
        }
        if self.guard_quit(ctx, Quit::WriteAll(bang))? {
            return Ok(());
        }
        self.ended(ctx, 0)
    }

    /// The way out taken: the region ended, and this stay asked, so
    /// no line or key after runs over it.
    fn ended(&self, ctx: &dyn Calls, code: u8) -> Result<(), Error> {
        let stay = self.stay()?;
        stay.surface.region()?.ends(ctx, code)?;
        stay.asked.set(true);
        self.repl_ending();
        Ok(())
    }

    /// List only drafts that expose an actual source identity: one
    /// whose `source` is not there ([`missing`]) is passed over.
    fn listed(&self, ctx: &dyn Calls) -> Result<Vec<Listed>, Error> {
        let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let mut listed = Vec::new();
        for draft in ops::children(ctx, list)? {
            listed.extend(self.listed_draft(ctx, &root, draft)?);
        }
        Ok(listed)
    }

    fn listed_draft(
        &self,
        ctx: &dyn Calls,
        root: &str,
        draft: Rd,
    ) -> Result<Option<Listed>, Error> {
        if !bufferlist::listed(ctx, draft)? {
            return Ok(None);
        }
        let Some(source) = draft_source(ctx, draft)? else {
            return Ok(None);
        };
        Ok(Some(Listed {
            draft,
            source,
            name: named(ctx, draft)?,
            path: self.listed_path(ctx, root, source)?,
        }))
    }

    fn listed_path(
        &self,
        ctx: &dyn Calls,
        root: &str,
        source: Rd,
    ) -> Result<String, Error> {
        let path = ops::where_is(ctx, source)?;
        let name = path.strip_prefix(root).and_then(|p| p.strip_prefix('/'));
        Ok(String::from(as_given(&self.dir.borrow(), name.unwrap_or(&path))))
    }

    fn list(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let (current, alternate) = {
            let vim = self.vim.borrow();
            (vim.buffer(), vim.alternate())
        };
        let mut out = String::new();
        for item in self.listed(ctx)? {
            let line =
                item.line(current, alternate, unsaved_draft(ctx, item.draft)?);
            let _ = writeln!(out, "{line}");
        }
        self.says(&out);
        Ok(())
    }

    fn switched(
        &self,
        ctx: &dyn Calls,
        to: Switch,
        bang: bool,
    ) -> Result<(), Error> {
        let destination = self.show_stay(ctx)?;
        let current = Some(destination.draft);
        let list = self.listed(ctx)?;
        let source = match to {
            Switch::Alternate => self.alternate(destination.window)?,
            Switch::Named(name) if name == "#" => {
                self.alternate(destination.window)?
            }
            Switch::Named(name) => self.by_name(&list, &name),
            Switch::Next | Switch::Previous => {
                let previous = matches!(to, Switch::Previous);
                neighbour(&list, current, previous).map(|item| item.source)
            }
        };
        let Some(source) = source else { return Ok(()) };
        // A buffer switch selects the retained draft, even if its file
        // has since been replaced. File opens check the source instead.
        if self.shown(ctx, source, "", bang, "", "")?
            && let Some(item) = list.iter().find(|b| b.source == source)
        {
            self.returning.set(Some(item.draft));
        }
        Ok(())
    }

    fn alternate(&self, window: Rd) -> Result<Option<Rd>, Error> {
        let alternate = self.vim.borrow().window_alternate(window)?;
        if alternate.is_none() {
            self.fails("E23: No alternate file");
        }
        Ok(alternate)
    }

    fn by_name(&self, list: &[Listed], name: &str) -> Option<Rd> {
        let found = list.iter().find(|item| item.name == name);
        if found.is_none() {
            self.fails(&format!("E86: Buffer {name} does not exist"));
        }
        found.map(|item| item.source)
    }

    fn guard_quit(&self, ctx: &dyn Calls, how: Quit) -> Result<bool, Error> {
        let current = self.stay()?.draft;
        Ok(self.repl_guard_origin(ctx, current, true)?
            || self.guard_others(ctx, current, Some(how))?)
    }

    /// A quit follows the unsaved draft; a Container door stays put.
    fn guard_others(
        &self,
        ctx: &dyn Calls,
        current: Rd,
        quit: Option<Quit>,
    ) -> Result<bool, Error> {
        let held = |draft| self.draft_names.borrow().contains_key(&draft);
        let Some((draft, source)) = other_unsaved(ctx, current, held)? else {
            return Ok(false);
        };
        let message = if let Some(source) = source {
            let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
            let path = self.listed_path(ctx, &root, source)?;
            format!("E162: No write since last change for buffer \"{path}\"")
        } else {
            String::from(E37)
        };
        let asked = if let Some(how) = quit {
            self.follow_change(ctx, draft, source, how == Quit::Force)?
        } else {
            false
        };
        self.fails(&message);
        if asked {
            self.greeting.replace(Some(message));
        }
        Ok(true)
    }

    fn follow_change(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
        force: bool,
    ) -> Result<bool, Error> {
        if self.focus_draft(ctx, draft)? {
            return Ok(false);
        }
        let destination = self.show_stay(ctx)?;
        let changed = self.unsaved_stay(ctx, &destination, true)?;
        if changed && !(force && destination.window == self.stay()?.window) {
            return Ok(false);
        }
        let asked = match source {
            Some(rd) => self.shown(ctx, rd, "", force, "", "")?,
            None => self.show_draft(ctx, draft, None, force)?,
        };
        if asked && changed {
            destination.discard_on_show.set(Some(Discard::Follow(draft)));
        }
        Ok(asked)
    }

    fn abandon(&self, ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        if self.stays.borrow().values().any(|stay| stay.draft == draft) {
            return Ok(());
        }
        self.discard_modified(ctx, draft)?;
        self.retire_source(ctx, draft)
    }

    fn show_draft(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
        bang: bool,
    ) -> Result<bool, Error> {
        let name =
            self.draft_names.borrow().get(&draft).cloned().unwrap_or_default();
        let asked =
            self.shown(ctx, source.unwrap_or(NONE), "vim", bang, &name, "")?;
        if asked {
            self.returning.set(Some(draft));
        }
        Ok(asked)
    }

    fn focus_draft(&self, ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
        self.windows_call(ctx, |call| self.focus_draft_window(ctx, call, draft))
    }

    fn focus_draft_window(
        &self,
        ctx: &dyn Calls,
        call: &mut reovim_client_api::windows::windows::Call<'_, &dyn Calls>,
        draft: Rd,
    ) -> Result<bool, Error> {
        let Some((window, tab)) = displayed_window(ctx, call, draft)? else {
            return Ok(false);
        };
        let before = call.current()?;
        if tab != before.tab {
            select_tab(ctx, tab)?;
        }
        let focus = Focus { window, direction: String::new() };
        let focused = call.focus(focus.clone())?;
        if focused == before.window
            && focused != window
            && self.active_output()?.is_some()
        {
            call.close(focused)?;
            call.focus(focus)?;
        }
        Ok(true)
    }

    fn closed(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<(), Error> {
        if self.repl_close_origin(ctx, name, bang)? {
            return Ok(());
        }
        let current = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let mut list = self.listed(ctx)?;
        let selected =
            list.iter().find(|item| item.name == name || item.path == name);
        let own = name.is_empty()
            || named(ctx, current)? == name
            || selected.is_some_and(|item| item.draft == current);
        if own && self.close_listing(ctx)? {
            return Ok(());
        }
        if own && self.active_output()?.is_some() {
            return self.close_output(ctx);
        }
        let (draft, source) = match (own, selected) {
            (true, _) => (current, self.vim.borrow().source()),
            (false, Some(item)) => (item.draft, Some(item.source)),
            (false, None) => {
                self.fails("E516: No buffers were deleted");
                return Ok(());
            }
        };
        if bang && self.discard_busy(ctx, draft)? {
            return Ok(());
        }
        if !(bang || own && self.is_repl()) && unsaved_draft(ctx, draft)? {
            self.fails(&format!(
                "E89: No write since last change for buffer {} \
                 (add ! to override)",
                named(ctx, draft)?
            ));
            return Ok(());
        }
        let typed = self.delete_command.borrow().clone().unwrap_or_else(|| {
            format!("bdelete{} {name}", if bang { "!" } else { "" })
        });
        let command = typed.trim_end();
        let view = self.view_of(draft).filter(|_| bang);
        if let Some(rd) = view
            && self.discard_busy(ctx, rd)?
        {
            return Ok(());
        }
        list.retain(|item| Some(item.draft) != view);
        if !self.release_draft_windows(ctx, draft, &list, command)? {
            return Ok(());
        }
        if let Some(view) = view {
            return self.delete_source(ctx, draft, view, list, command);
        }
        if own {
            return self.close_current(ctx, draft, source, &list);
        }
        if bang {
            self.discard_modified(ctx, draft)?;
        }
        self.retire_source(ctx, draft)
    }

    fn close_current(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Option<Rd>,
        list: &[Listed],
    ) -> Result<(), Error> {
        if self.repl_return_origin(ctx)? {
            return Ok(());
        }
        let alternate = self.vim.borrow().alternate();
        let to = replacement(list, Some(draft), alternate)
            .map(|item| item.source)
            .filter(|to| Some(*to) != source)
            .unwrap_or(NONE);
        // Listings own their drafts until their final view is detached.
        let listing = self.owns_directory_draft(draft)
            || source.is_some_and(|s| self.outputs.borrow().contains_key(&s));
        if self.shown(ctx, to, "", true, "", "")? && !self.is_repl() && !listing
        {
            self.stay()?.discard_on_show.set(Some(Discard::Delete));
        }
        Ok(())
    }

    fn save_all(&self, ctx: &dyn Calls, bang: bool) -> Result<bool, Error> {
        if !self.repl_writable() {
            return Ok(false);
        }
        let current = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let listed = self.listed(ctx)?;
        let root = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let candidates =
            ops::children(ctx, root)?.into_iter().filter(|draft| {
                *draft == current
                    || listed.iter().any(|item| item.draft == *draft)
            });
        saves::continue_all(self, ctx, candidates.collect(), bang)
    }

    fn write_candidate(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        current: Rd,
        bang: bool,
    ) -> Result<bool, Error> {
        if !unsaved_draft(ctx, draft)? {
            return Ok(true);
        }
        if draft != current {
            return self.start_other(ctx, draft, bang);
        }
        let unnamed =
            self.vim.borrow().source().is_none() && self.stay()?.name.is_none();
        if unnamed {
            self.fails(&format!(
                "E141: No file name for buffer {}",
                named(ctx, draft)?
            ));
            return Ok(false);
        }
        self.start_write(ctx, bang)
    }

    fn warn_stale(
        &self,
        ctx: &dyn Calls,
        numbered: Option<Rd>,
    ) -> Result<(), Error> {
        let (subject, paged, mounted) = if let Some(rd) = numbered {
            let apis = ops::info(ctx, rd)?.apis;
            (
                format!("buffer {} ", named(ctx, rd)?),
                apis.contains(&reovim_text_api::pages::hash()),
                self.mounted_file(rd).is_some(),
            )
        } else {
            (
                String::new(),
                self.vim.borrow().is_paged(),
                self.stay()?.mounted.get().is_some(),
            )
        };
        let advice = if paged {
            ":q! quits without saving"
        } else if mounted {
            ":e! takes theirs"
        } else {
            let draft = numbered.unwrap_or(self.stay()?.draft);
            saves::advice(ctx, draft)?
        };
        self.fails(&format!(
            "W12: {subject}changed in another Client. {advice}"
        ));
        Ok(())
    }

    /// A write that answered `Stale`: W12 said of that draft, its own
    /// marked stale as any refused flush marks it.
    fn write_failed(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        current: Rd,
        error: Error,
    ) -> Result<bool, Error> {
        if error != Error::Stale {
            self.fails(&format!("{E212}: {error:?}"));
            return Ok(false);
        }
        if draft == current {
            self.stale(ctx, None, |_| Err(Error::Stale))?;
        }
        self.warn_stale(ctx, Some(draft))?;
        Ok(false)
    }

    /// `:exp[lore][!] [NAME]`: the Client asked to show an rd in this
    /// region, which is the end of this Vim. `NAME` is resolved where
    /// the editor stands, as `:w NAME` is, and with
    /// no name it is the directory the file is in. Whatever is there
    /// goes to the Client's table, a Container to a listing and a cell
    /// to another Vim; a name that is not there is E344. The swap
    /// retains file drafts. A Container door refuses unsaved drafts
    /// unless forced, since the next Plugin may end the Client.
    fn explore(
        &self,
        ctx: &dyn Calls,
        name: Option<&str>,
        bang: bool,
    ) -> Result<(), Error> {
        let Some(name) = name else {
            return self
                .shown(ctx, self.here(ctx)?, "", bang, "", "")
                .map(drop);
        };
        // Nothing is being left for a name that leads nowhere, so
        // there is nothing for the bang to override yet.
        let Some(target) = self.at(ctx, name)? else {
            self.fails(&format!("{E344} \"{name}\" in cdpath"));
            return Ok(());
        };
        self.shown(ctx, target, "", bang, "", "").map(drop)
    }

    /// `:e[dit][!] PATH[:LOCATOR]`: the file that name holds in this
    /// region, which the Client's table gives another Vim. The name is
    /// resolved as `:explore`'s is; a missing ordinary path becomes
    /// a named draft without creating a file.
    ///
    /// A file of the whole name wins, so `:e a:b` over a file `a:b`
    /// opens it; only a name no file holds is split. `gF` comes in
    /// here too, its `PATH:LOCATOR` being the one the person typed.
    fn edited(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<(), Error> {
        if !bang || self.mounted.borrow().is_none() {
            return self.edit_path(ctx, name, bang);
        }
        let stay = self.show_stay(ctx)?;
        let discard = self.last_mounted_window(&stay);
        if discard && self.discard_busy(ctx, stay.draft)? {
            return Ok(());
        }
        self.edit_path(ctx, name, bang)?;
        if discard && self.stay()?.leaving.get() {
            stay.discard_on_show.set(Some(Discard::Delete));
        }
        Ok(())
    }

    fn edit_path(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<(), Error> {
        if name == "#" {
            return self.switched(ctx, Switch::Alternate, bang);
        }
        let home = self.home_directory.borrow();
        let name = path::expand_home(name, home.as_deref());
        let (from, rest) = self.from(&name);
        let result = match resolve_reference(ctx, from, rest) {
            Ok(Some((target, locator))) => {
                self.opening(ctx, target, bang, locator)
            }
            Ok(None) => self.edit_missing(ctx, &name, bang),
            Err(Error::Unsupported) => {
                self.fails(&format!("{E345} \"{name}\" in path"));
                Ok(())
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            return self.failed_effect(ctx, &format!("edit {name}"), error);
        }
        Ok(())
    }

    /// The region over `target`, landing where `locator` says. The
    /// file already shown is not asked for again (see [`Self::shown`]),
    /// so its locator lands here instead of at a next stay's first
    /// frame: `:e README.md:12` goes to line 12 either way.
    fn opening(
        &self,
        ctx: &dyn Calls,
        target: Rd,
        bang: bool,
        locator: &str,
    ) -> Result<(), Error> {
        if self.vim.borrow().source() != Some(target) {
            return self.shown(ctx, target, "", bang, "", locator).map(drop);
        }
        self.edit_current(ctx, bang)?;
        if !locator.is_empty() {
            self.vim.borrow_mut().goto(locator);
        }
        Ok(())
    }

    fn edit_missing(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<(), Error> {
        let Some(anchored) = self.new_name(ctx, name)? else {
            self.fails(&format!("{E345} \"{name}\" in path"));
            return Ok(());
        };
        self.shown(ctx, NONE, "", bang, &anchored, "").map(drop)
    }

    /// Normalize in tree coordinates before checking the mirror boundary.
    fn new_name(
        &self,
        ctx: &dyn Calls,
        name: &str,
    ) -> Result<Option<String>, Error> {
        let (from, rest) = self.from(name);
        let first = rest.split('/').next().unwrap_or_default();
        if first
            .strip_prefix("rd:")
            .and_then(|n| n.parse::<u64>().ok())
            .is_some()
        {
            return Ok(None);
        }
        let base = ops::where_is(ctx, from)?;
        let path = reovim_sdk::path::under(&base, rest);
        let root = ops::where_is(ctx, self.root.get().unwrap_or(ROOT))?;
        let prefix = format!("{}/", root.trim_start_matches('/'));
        Ok(path
            .strip_prefix(&prefix)
            .filter(|name| !name.is_empty())
            .map(String::from))
    }

    /// Recover the shared head after a refused edit, or for a draft
    /// without an external source.
    fn reload(&self, mut ctx: &dyn Calls, bang: bool) -> Result<(), Error> {
        if !bang {
            self.sync(ctx)?;
        }
        draft::Call(&mut ctx, self.handle()?).reload()?;
        self.stay()?.stale.set(false);
        self.reloaded(ctx)
    }

    /// `:cli[!]`: a shell in this region, which the Client's table
    /// gives by name and no shape gives at all. It opens where the `:`
    /// line's own lines stand, the Shell's cwd, so `:cd` moves what
    /// `:cli` opens over as it moves what `:ls` lists.
    fn cli(&self, ctx: &dyn Calls, bang: bool) -> Result<(), Error> {
        let cwd = self.shell.borrow().cwd();
        self.shown(ctx, cwd, "cli", bang, "", "").map(drop)
    }

    /// The Client asked to show `target` in this region, in the Plugin
    /// `plugin` names or, with an empty name, in the one its table
    /// gives that rd's shape. This is the end of this Vim: the swap
    /// retains file drafts; a modified source-less draft needs force.
    /// A directory listing also guards other modified drafts. False
    /// means no ask went out, for a refusal or same-source selection;
    /// the caller then stores no arrival or closing state.
    ///
    /// `locator` rides in the ask to whatever Plugin serves the
    /// target, which reads it at its own first frame; nothing here
    /// reads it.
    fn shown(
        &self,
        ctx: &dyn Calls,
        target: Rd,
        plugin: &str,
        bang: bool,
        name: &str,
        locator: &str,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        let destination = self.show_stay(ctx)?;
        if stay.window == destination.window
            && Some(target) == self.vim.borrow().source()
            && plugin.is_empty()
        {
            return Ok(false);
        }
        // An open request is queued on the focused pane for a later frame.
        if self.settling_handover.get() {
            self.fails(E788);
            return Ok(false);
        }
        let mounted = self.mount_contains(ctx, target)?;
        let plugin = if mounted && plugin.is_empty() { "vim" } else { plugin };
        let file = target == NONE
            || !ops::info(ctx, target)?.flags.contains(Flags::CONTAINER);
        if !file && plugin.is_empty() && self.serves_directories() {
            return self.open_directory(ctx, target, bang);
        }
        if !self.can_leave_for(ctx, &destination, file, plugin, bang)? {
            return Ok(false);
        }
        self.request_show(
            ctx,
            &stay,
            open::Ask {
                target,
                plugin: String::from(plugin),
                name: String::from(name),
                line: 0,
                locator: String::from(locator),
            },
        )?;
        if mounted && plugin == "vim" {
            self.mount_transfer();
        }
        if (file || mounted) && matches!(plugin, "" | "vim") {
            stay.leaving.set(true);
        }
        Ok(true)
    }

    fn show_stay(&self, ctx: &dyn Calls) -> Result<Rc<Stay>, Error> {
        let stay = self.stay()?;
        let target = self.windows_call(ctx, |c| c.destination(stay.window))?;
        self.stays.borrow().get(&target).cloned().ok_or(Error::Unsupported)
    }

    fn can_leave_for(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        file: bool,
        plugin: &str,
        bang: bool,
    ) -> Result<bool, Error> {
        if self.returning.get().is_none()
            && self.repl_guard_origin(ctx, stay.draft, true)?
        {
            return Ok(false);
        }
        if bang {
            return Ok(true);
        }
        if self.unsaved_stay(ctx, stay, !file)? {
            self.fails(E37);
            return Ok(false);
        }
        Ok(file
            || plugin == "cli"
            || !self.guard_others(ctx, stay.draft, None)?)
    }

    /// Where `:cd` left the Shell, taken as the directory Vim works
    /// in too, which is what nvim's `:cd` does: `:w NAME`, `:edit
    /// NAME` and `:explore NAME` resolve there from now on, and Tab
    /// completes there. A cwd outside the mirror leaves it where it
    /// was, no file of the editor's being under one.
    fn rebased(&self, ctx: &dyn Calls, cwd: Rd) -> Result<(), Error> {
        let root = self.root.get().unwrap_or(ROOT);
        let mut at = cwd;
        while at != root && at != ROOT {
            at = ops::parent(ctx, at)?;
        }
        if at == root {
            self.cwd.set(Some(cwd));
        }
        Ok(())
    }

    /// The names that may stand where `word` does: the children of
    /// where the editor stands, or of what `word` names under it.
    ///
    /// A leading `/` is the mirror's own root, where `:w /NAME`
    /// writes, and not the tree's, so it comes off the word and goes
    /// back on what is found.
    fn names(&self, ctx: &dyn Calls, word: &str) -> Vec<String> {
        let (from, rest) = self.from(word);
        let found = ops::paths(ctx, from, rest);
        if !word.starts_with('/') {
            return found;
        }
        found.into_iter().map(|name| format!("/{name}")).collect()
    }

    /// Where `:explore` with no name looks: the directory the Buffer's
    /// source is in, or, over nothing, the one the editor stands in.
    fn here(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        if let Some(directory) = self.current_directory() {
            return Ok(directory);
        }
        let source = self.vim.borrow().source();
        let cwd = self.cwd.get().unwrap_or(ROOT);
        source.map_or(Ok(cwd), |source| ops::parent(ctx, source))
    }

    /// The rd `path` names, or `None` where the tree has nothing
    /// there: the walk stops at the first name that is not.
    fn at(&self, ctx: &dyn Calls, path: &str) -> Result<Option<Rd>, Error> {
        let (from, rest) = self.from(path);
        match cell::resolve(ctx, from, rest) {
            Err(_) => Ok(None),
            found => found.map(Some),
        }
    }

    /// Where a path of the person's starts and what is left of it: the
    /// mirror's own root for a leading `/`, where `:w /NAME` writes
    /// and not the tree's, else where the editor stands.
    fn from<'a>(&self, path: &'a str) -> (Rd, &'a str) {
        let (from, rest) = path.strip_prefix('/').map_or_else(
            || (self.cwd.get(), path),
            |rest| (self.root.get(), rest.trim_start_matches('/')),
        );
        (from.unwrap_or(ROOT), rest)
    }

    /// Whether `path` is a directory in the tree; the empty path
    /// names where the editor stands, which always is.
    fn directory(&self, ctx: &dyn Calls, path: &str) -> Result<bool, Error> {
        let Some(rd) = self.at(ctx, path)? else { return Ok(false) };
        Ok(ops::info(ctx, rd)?.flags.contains(Flags::CONTAINER))
    }

    /// The rd of the file `path` names, made: every missing directory
    /// on the way by `mkdir`, then `create` for the file itself.
    /// `None` when a file is there already and `bang` does not say to
    /// write over it.
    fn making(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
    ) -> Result<Option<Rd>, Error> {
        let (dir, name) = self.write_parent(ctx, path)?;
        match made(ctx, dir, "create", name) {
            Err(Error::Stale) if bang => ops::lookup(ctx, dir, name).map(Some),
            Err(Error::Stale) => Ok(None),
            made => made.map(Some),
        }
    }

    fn write_parent<'a>(
        &self,
        ctx: &dyn Calls,
        path: &'a str,
    ) -> Result<(Rd, &'a str), Error> {
        let (from, rest) = self.from(path);
        let steps = rest.split('/').filter(|n| !n.is_empty() && *n != ".");
        let names: Vec<&str> = steps.collect();
        let Some((name, dirs)) = names.split_last() else {
            return Err(Error::Invalid);
        };
        let mut dir = from;
        for step in dirs {
            dir = below(ctx, dir, step)?;
        }
        Ok((dir, name))
    }

    /// Whether the Buffer holds what its source has not.
    fn unsaved(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        self.unsaved_stay(ctx, self.stay()?.as_ref(), true)
    }

    fn unsaved_stay(
        &self,
        mut ctx: &dyn Calls,
        stay: &Stay,
        include_named: bool,
    ) -> Result<bool, Error> {
        if self.repl_buffer(stay.draft) || !stay.modifiable {
            return Ok(false);
        }
        let guarded = match draft_source(ctx, stay.draft)? {
            Some(_) => include_named,
            None => self.draft_names.borrow().contains_key(&stay.draft),
        };
        if !guarded {
            return Ok(false);
        }
        let revisions = history::Call(&mut ctx, stay.h).tree()?;
        Ok(revisions.head != revisions.published)
    }
}

const fn closed_draft(result: Result<(), Error>) -> Result<(), Error> {
    match result {
        Ok(()) | Err(Error::Stale) => Ok(()),
        Err(error) => Err(error),
    }
}

fn draft_source(ctx: &dyn Calls, draft: Rd) -> Result<Option<Rd>, Error> {
    match ops::lookup(ctx, draft, "source") {
        Ok(child) => decode(&ops::bytes(ctx, child)?).map(Some),
        Err(error) if missing(error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn other_unsaved(
    ctx: &dyn Calls,
    current: Rd,
    include_unnamed: impl Fn(Rd) -> bool,
) -> Result<Option<(Rd, Option<Rd>)>, Error> {
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
    for draft in ops::children(ctx, list)? {
        if draft == current || !bufferlist::listed(ctx, draft)? {
            continue;
        }
        let source = draft_source(ctx, draft)?;
        if (source.is_some() || include_unnamed(draft))
            && unsaved_draft(ctx, draft)?
        {
            return Ok(Some((draft, source)));
        }
    }
    Ok(None)
}

fn displayed_window(
    ctx: &dyn Calls,
    call: &mut reovim_client_api::windows::windows::Call<'_, &dyn Calls>,
    draft: Rd,
) -> Result<Option<(Rd, Rd)>, Error> {
    let root = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    for window in ops::children(ctx, root)? {
        let info = call.inspect(window)?;
        if info.over == draft {
            return Ok(Some((window, info.tab)));
        }
    }
    Ok(None)
}

fn select_tab(mut ctx: &dyn Calls, tab: Rd) -> Result<(), Error> {
    let manager = cell::resolve(ctx, ROOT, "/self/dev/tabs")?;
    let h = ctx.open(manager, Rights::WRITE)?;
    let selected = tabs::Call(&mut ctx, h).select(tab);
    ops::close(ctx, h)?;
    selected
}

impl Listed {
    fn line(
        &self,
        current: Option<Rd>,
        alternate: Option<Rd>,
        dirty: bool,
    ) -> String {
        let marker = if Some(self.draft) == current {
            '%'
        } else if Some(self.source) == alternate {
            '#'
        } else {
            ' '
        };
        let modified = if dirty { '+' } else { ' ' };
        format!("{} {marker}{modified} {}", self.name, self.path)
    }
}

fn replacement(
    list: &[Listed],
    current: Option<Rd>,
    alternate: Option<Rd>,
) -> Option<&Listed> {
    list.iter()
        .find(|item| Some(item.source) == alternate)
        .or_else(|| neighbour(list, current, false))
}

fn neighbour(
    list: &[Listed],
    current: Option<Rd>,
    previous: bool,
) -> Option<&Listed> {
    let at = list.iter().position(|item| Some(item.draft) == current);
    let len = list.len();
    if len == 0 {
        return None;
    }
    let index = match (at, previous) {
        (Some(at), false) => (at + 1) % len,
        (Some(at), true) => (at + len - 1) % len,
        (None, false) => 0,
        (None, true) => len - 1,
    };
    Some(&list[index])
}

fn unsaved_draft(mut ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    if !ops::info(ctx, draft)?.apis.contains(&history::hash()) {
        return Ok(false);
    }
    let h = ctx.open(draft, Rights::READ)?;
    let result = history::Call(&mut ctx, h).tree();
    let closed = ops::close(ctx, h);
    let tree = result?;
    closed?;
    Ok(tree.head != tree.published)
}

fn needs_eol(bytes: &[u8]) -> bool {
    !bytes.is_empty() && !bytes.ends_with(b"\n")
}

fn start_draft(
    mut ctx: &dyn Calls,
    h: Handle,
    rd: Rd,
    bang: bool,
) -> Result<Rd, Error> {
    let apis = ops::info(ctx, rd)?.apis;
    if apis.contains(&reovim_text_api::pages::hash())
        || !apis.contains(&text::hash())
    {
        return saves::start_source(ctx, h, &apis, bang);
    }
    let bytes = ops::whole(ctx, h)?;
    if needs_eol(&bytes) {
        let at = bytes.len() as u64;
        if apis.contains(&reovim_client_api::outside::hash()) {
            reovim_client_api::outside::Call(&mut ctx, h).finish_line(at)?;
        } else {
            text::Call(&mut ctx, h).replace(text::Edit {
                at,
                len: 0,
                text: String::from("\n"),
            })?;
        }
    }
    saves::start_source(ctx, h, &apis, bang)
}

/// The file as the person named it: `name`, a path under the root,
/// read from `dir`, the directory the Client started in, when it is
/// below it, as nvim says the path it was given.
fn as_given<'a>(dir: &str, name: &'a str) -> &'a str {
    name.strip_prefix(dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(name)
}

/// What `start` finds once, the very first time, and every later
/// `start` leaves as `:cd` and the shell's own runs left it.
struct Kept {
    dir: String,
    root: Rd,
    cwd: Rd,
    shell: Shell,
    clip: Option<Rd>,
}

/// Where the editor stands, found from `region`: the directory the
/// Client started in, the mirror's own root, where that directory is
/// under it, completion state over that directory, and the clipboard
/// rd when the Client serves one.
fn kept_of(ctx: &dyn Calls, region: &Region) -> Result<Kept, Error> {
    let dir = region.cwd(ctx)?;
    // The fs Module mirrors the directory the editor runs over, so
    // every name of the person's is under it and a leading `/` is its
    // root. A tree with no mirror leaves the editor at the tree's own
    // root, which is a place to stand.
    let root = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap_or(ROOT);
    let cwd = cell::resolve(ctx, root, &dir).unwrap_or(root);
    let shell = Shell::at(cwd, ops::where_is(ctx, cwd)?);
    let clip = cell::resolve(ctx, ROOT, "/self/dev/clipboard").ok();
    Ok(Kept { dir, root, cwd, shell, clip })
}

/// What Vim registers under its home, in the order `ls` shows them,
/// after the `view` it is handed: the state it holds read out of the
/// engine, and `bin`, whose names are the `:` line's own.
///
/// Every register that can exist is registered here, filled or not,
/// because the Host asks a Container to list itself once and answers
/// from its table ever after: one first filled later would never be
/// listed.
///
/// Each bin reports its declared typed command operation.
fn registered(
    ctx: &dyn Calls,
    home: Rd,
    view: Rd,
    fresh: bool,
) -> Result<Cells, Error> {
    let node = |at, name: &str, flags, decls: &[Decl]| {
        let rd = ctx.register(DRIVER, at, Some(name))?;
        ctx.report(rd, flags, decls)?;
        Ok::<Rd, Error>(rd)
    };
    let read = |at, name: &str, flags| node(at, name, flags, &[]);
    let one = Flags::READ;
    let held = one.union(Flags::CONTAINER);
    let snapshot = fresh.then(|| read(home, "snapshot", one)).transpose()?;
    let over_buffer = read(home, "over", one)?;
    let mode = read(home, "mode", one)?;
    let kind = read(home, "kind", one)?;
    let pending = read(home, "pending", one)?;
    let saving = node(home, "saving", one, &[saving::decl()])?;
    let under = read(home, "registers", held)?;
    let mut registers = BTreeMap::new();
    for name in core::iter::once('"')
        .chain('0'..='9')
        .chain('a'..='z')
        .chain(core::iter::once('-'))
    {
        registers.insert(read(under, &format!("{name}"), one)?, name);
    }
    let marks = read(home, "marks", one)?;
    let jumps = read(home, "jumps", one)?;
    let recording = read(home, "recording", one)?;
    let (over, options) = view_options::registered(ctx, home)?;
    let folds = node(home, "folds", one, &[reovim_client_api::folds::decl()])?;
    let keymap = node(
        home,
        "keymap",
        one,
        &[reovim_client_api::chrome::keymap::decl()],
    )?;
    let point = read(home, "point", one)?;
    let search = read(home, "search", one)?;
    let searching = read(home, "searching", one)?;
    let prompt =
        node(home, "prompt", one.union(Flags::WRITE), &[prompt::decl()])?;
    let pick = node(
        home,
        "pick",
        one.union(Flags::WRITE),
        &[
            reovim_client_api::chrome::pick_owner::decl(),
            reovim_plugin_vim::bins::pick_source::decl(),
        ],
    )?;
    let bin = command_tree::Bin::new(read(home, "bin", held)?);
    let resolve = read(home, "resolve", held)?;
    let insert = read(resolve, "insert.fipe", one)?;
    Ok(Cells {
        view,
        snapshot,
        over: over_buffer,
        prompt,
        pick,
        regions: cell::resolve(ctx, ROOT, "/self/dev/regions")?,
        mode,
        kind,
        pending,
        saving,
        registers,
        marks,
        jumps,
        recording,
        options,
        options_root: over,
        folds,
        keymap,
        point,
        search,
        searching,
        bin,
        insert,
    })
}

/// `/self/vim/marks`: a line a mark, `NAME LINE COLUMN`, the line
/// from 1 and the column from 0 as nvim's `:marks` has them, a file
/// mark's followed by where its source is. Letters come before the
/// punctuation marks not because nvim orders them so, but because a
/// test that only reads the first row (smoke wants `a 1 0`) needs a
/// letter mark there when one is set.
fn marks_listed(ctx: &dyn Calls, vim: &Vim, window: Rd) -> Option<String> {
    let mut out = String::new();
    for (name, pos, source) in vim.window_marks(window).ok()? {
        let _ = write!(out, "{name} {} {}", pos.line + 1, pos.column);
        if let Some(source) = source {
            let path = ops::where_is(ctx, source).unwrap_or_default();
            let _ = write!(out, " {path}");
        }
        let _ = writeln!(out);
    }
    Some(out)
}

/// `/self/vim/jumps`: a line a jump, oldest first, `>` before the one
/// the list stands at and a space before the rest, then `LINE COLUMN`
/// as the `marks` cell counts them, then where a jump of another
/// source than this Buffer's is.
fn jumps_listed(ctx: &dyn Calls, vim: &Vim, window: Rd) -> Option<String> {
    let mut out = String::new();
    let (at, list) = vim.window_jumps(window).ok()?;
    for (i, (pos, elsewhere)) in list.into_iter().enumerate() {
        let mark = if i == at { '>' } else { ' ' };
        let _ = write!(out, "{mark}{} {}", pos.line + 1, pos.column);
        if let Some(source) = elsewhere {
            let path = ops::where_is(ctx, source).unwrap_or_default();
            let _ = write!(out, " {path}");
        }
        let _ = writeln!(out);
    }
    Some(out)
}

/// The name an rd stands at, which is which name a call is on.
///
/// # Errors
/// As `Op::Info`; `Unsupported` for an rd with no name.
pub fn named(ctx: &dyn Calls, rd: Rd) -> Result<String, Error> {
    ops::info(ctx, rd)?.name.ok_or(Error::Unsupported)
}

/// `candidates` without one of Vim's own abbreviations: Tab offers
/// what a person may type in full, `write` and `watch` alike, and not
/// every shorter node the shell's exact lookup also finds — a
/// candidate [`canonical`] answers back changed is one of those and
/// is dropped; one from another directory of PATH, `canonical`
/// finding no abbreviation of its own, answers itself and stands.
fn canonical_only(candidates: Vec<String>) -> Vec<String> {
    candidates.into_iter().filter(|name| canonical(name) == name).collect()
}

/// Whether a failed lookup says the name is simply not there: a draft
/// over nothing holds no `source` row, which the Client answers
/// `Invalid` for as the Kernel's own lookup does, and one whose row
/// went while a listing walked is `Gone`.
const fn missing(error: Error) -> bool {
    matches!(error, Error::Gone | Error::Invalid)
}

/// `path`, which is under the mirror's own root, as a path of the
/// person's: the leading `/` that says to read it from there and not
/// from where the editor stands.
fn rooted(path: &str) -> String {
    format!("/{path}")
}

/// `path` from `dir`, both names under the mirror's root: the names
/// they do not share, and `..` for each of `dir`'s that is left.
fn from_dir(dir: &str, path: &str) -> String {
    let split = |at: &str| -> Vec<String> {
        at.split('/')
            .filter(|part| !part.is_empty())
            .map(String::from)
            .collect()
    };
    let (dir, path) = (split(dir), split(path));
    let same = dir.iter().zip(&path).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = alloc::vec![".."; dir.len() - same];
    out.extend(path[same..].iter().map(String::as_str));
    out.join("/")
}

/// The directory `name` under `dir`, made when it is not there yet;
/// `..` is the walk's own move and makes nothing.
fn below(ctx: &dyn Calls, dir: Rd, name: &str) -> Result<Rd, Error> {
    if name == ".." {
        return ops::parent(ctx, dir);
    }
    match ops::lookup(ctx, dir, name) {
        Err(Error::Gone) => made(ctx, dir, "mkdir", name),
        found => found,
    }
}

/// `create` or `mkdir` of the fs api on the directory `dir`: the rd
/// it made.
fn made(
    ctx: &dyn Calls,
    dir: Rd,
    method: &str,
    name: &str,
) -> Result<Rd, Error> {
    let input = encode(&String::from(name));
    let out = ops::call_by_name(ctx, dir, method, input)?;
    decode(&out)
}

/// Each presentation retains the severity of the value it came from.
fn logged_value(
    ctx: &dyn Calls,
    value: &reovim_client_api::exec::Located,
) -> Result<(), Error> {
    let level = if value.tier == 1 { 4 } else { 6 };
    let plain = reovim_sdk::sgr::plain(&value.output);
    let output = String::from_utf8_lossy(&plain);
    logged(
        ctx,
        level,
        &format!("init:{}: {}", value.line, output.trim_end_matches('\n')),
    )
}

/// Keep the unit label and physical line, dropping its column.
fn logged_unit(ctx: &dyn Calls, diagnostic: &str) -> Result<(), Error> {
    let mut fields = diagnostic.splitn(4, ':');
    let label = fields.next().ok_or(Error::Invalid)?;
    let line = fields.next().ok_or(Error::Invalid)?;
    let _column = fields.next().ok_or(Error::Invalid)?;
    let message = fields.next().ok_or(Error::Invalid)?.trim_start();
    logged(ctx, 4, &format!("{label}:{line}: {message}"))
}

/// Startup diagnostics share the Kernel's bounded log and severity levels.
fn logged(ctx: &dyn Calls, level: u8, text: &str) -> Result<(), Error> {
    let log = cell::resolve(ctx, ROOT, "/sys/log")?;
    ops::put(ctx, log, format!("<{level}>{text}").into_bytes()).map(|_| ())
}

fn clock_now(ctx: &dyn Calls) -> Result<u64, Error> {
    let clock = cell::resolve(ctx, ROOT, "/self/dev/clock")?;
    decode(&ops::bytes(ctx, clock)?)
}

fn startup_observed<T>(
    observer: Option<fn(&str, bool)>,
    phase: &str,
    work: impl FnOnce() -> T,
) -> T {
    let Some(observer) = observer else { return work() };
    observer(phase, true);
    let result = work();
    observer(phase, false);
    result
}

type StartupObserver = fn(&str, bool);

fn local_draft(ctx: &dyn Calls, rd: Rd) -> Option<Rd> {
    if rd == NONE {
        return None;
    }
    ops::info(ctx, rd).ok()?.apis.contains(&draft::hash()).then_some(rd)
}

#[cfg(test)]
mod macro_queue_tests {
    use super::*;

    #[test]
    fn a_flush_notice_is_emitted_once_for_its_handle_and_generation() {
        let editor = Editor::default();
        let status = draft::Status {
            pending: false,
            uncertain: false,
            error: String::new(),
            notice: 42,
            message: String::from("large raw change saved in 2 steps"),
            held: false,
        };
        editor.flush_message(Handle(11), &status);
        assert_eq!(editor.message(), status.message);
        editor.says("next key");
        editor.flush_message(Handle(11), &status);
        assert_eq!(editor.message(), "next key");
        editor.flush_message(Handle(12), &status);
        assert_eq!(editor.message(), status.message);
    }

    /// One key of `origin`, its press of no clock and no source: what
    /// the engine's own tests call `tapped`, which is the engine's and
    /// not this crate's to hand out.
    fn tapped(key: Key, origin: u64) -> Input {
        let press = keyboard::Press { key: 0, when: 0, source: NONE };
        reovim_plugin_vim::keyed(key, origin, &press)
    }

    #[test]
    fn recursive_tails_are_bounded_and_keep_typed_input() {
        let editor = Editor::default();
        // The press its keys carry: the input the engine is running,
        // which here is one key a person typed and nothing else.
        editor.vim.borrow_mut().key(tapped(Key::Esc, TYPED));
        editor.spent.set(BUDGET - 3);
        editor.queue.borrow_mut().push_back(tapped(Key::Char('x'), TYPED));
        editor.replayed(alloc::vec![Key::Char('@').code(); 100], false);
        editor.replayed(alloc::vec![Key::Char('a').code(); 100], false);
        let queue = editor.queue.borrow();
        assert_eq!(
            queue.iter().filter(|q| q.origin == origin::FED).count(),
            4,
            "only the remaining budget and its sentinel"
        );
        assert_eq!(queue.back(), Some(&tapped(Key::Char('x'), TYPED)));
    }

    /// A `<C-c>` a macro fed is a key of its run and waits as any
    /// other does; a person's ends the wait wherever it stands.
    #[test]
    fn a_fed_ctrl_c_does_not_end_a_wait() {
        let (_rig, editor, _host, _tui) = scene("wait-fed-ctrl-c");
        let mut queue = editor.queue.borrow_mut();
        queue.push_back(tapped(Key::Ctrl('c'), origin::FED));
        drop(queue);
        assert_eq!(editor.interrupting(), None);
        editor.queue.borrow_mut().push_back(tapped(Key::Ctrl('c'), TYPED));
        assert_eq!(editor.interrupting(), Some(1));
    }

    #[test]
    fn a_typed_interrupt_reaches_the_run_ahead_of_queued_macro_keys() {
        queued_interrupt(true);
        queued_interrupt(false);
    }

    fn queued_interrupt(admission: bool) {
        use reovim_client_api::{execution, notebook as api};
        let (_rig, editor, host, _tui) = scene("run-queued-interrupt");
        let service = reovim_plugin_notebook::Notebook::new();
        let booted = service.booted();
        let module =
            host.load("notebook", booted.module, booted.drivers).unwrap();
        let own = host.own();
        let mut ctx: &dyn Calls = &own;
        let node = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
        let handle = ctx.open(node, Rights::WRITE).unwrap();
        let run = api::Call(&mut ctx, handle).start(0).unwrap();
        ops::close(ctx, handle).unwrap();
        let fed = alloc::vec![
            tapped(Key::Char('x'), origin::FED),
            tapped(Key::Ctrl('c'), origin::FED),
        ];
        editor.queue.borrow_mut().extend(fed.clone());
        if admission {
            editor
                .notebook_input(ctx, tapped(Key::Ctrl('c'), TYPED).press)
                .unwrap();
        } else {
            editor.queue.borrow_mut().push_back(tapped(Key::Ctrl('c'), TYPED));
            assert!(!editor.waited(ctx).unwrap());
        }
        let mut pending = VecDeque::from(fed);
        pending.push_back(tapped(Key::Ctrl('c'), TYPED));
        assert_eq!(*editor.queue.borrow(), pending);
        service.tick(&host.calls(module));
        let handle = ctx.open(run, Rights::READ).unwrap();
        assert_eq!(
            execution::Call(&mut ctx, handle).state().unwrap().phase,
            "interrupted"
        );
        ops::close(ctx, handle).unwrap();
        editor.queue.borrow_mut().drain(..2);
        let before = editor.text();
        editor.vim.borrow_mut().key(tapped(Key::Char('d'), TYPED));
        assert_eq!(editor.vim.borrow().showcmd(), "d");
        assert!(editor.step(ctx).unwrap());
        assert_eq!(editor.vim.borrow().showcmd(), "");
        assert_eq!(editor.text(), before);
        assert!(editor.queue.borrow().is_empty());
    }

    /// The hand-off is the whole batch at once, in the order the keys
    /// were taken, and the engine keeps no copy of what it let go —
    /// so a frame that ends no key, a crank of a waiting search, does
    /// not queue them again.
    #[test]
    fn a_release_batch_is_queued_whole_in_order() {
        let (_rig, editor, _host, _tui) = scene("bind-released-batch");
        let mut vim = editor.vim.borrow_mut();
        vim.bind("dxy", "nohlsearch");
        for key in [Key::Char('d'), Key::Char('x'), Key::Char('z')] {
            vim.key(tapped(key, TYPED));
        }
        drop(vim);
        editor.tail();
        let queued = || -> Vec<u64> {
            editor.queue.borrow().iter().map(|input| input.press.key).collect()
        };
        let keys: Vec<u64> = [Key::Char('d'), Key::Char('x'), Key::Char('z')]
            .into_iter()
            .map(Key::code)
            .collect();
        assert_eq!(queued(), keys, "the whole batch, in the order taken");
        editor.tail();
        assert_eq!(queued(), keys, "and the engine keeps no second copy");
    }

    /// The replay bound keeps the fed prefix the remaining budget can
    /// reach; a released key charges nothing, so it is no part of
    /// that count and stands where a fed key past the bound goes.
    #[test]
    fn the_replay_bound_does_not_count_a_key_a_prefix_let_go() {
        let editor = Editor::default();
        editor.vim.borrow_mut().key(tapped(Key::Esc, TYPED));
        editor.spent.set(BUDGET);
        let released =
            Input { released: true, ..tapped(Key::Char('h'), origin::FED) };
        let mut queue = editor.queue.borrow_mut();
        queue.push_back(released.clone());
        queue.push_back(tapped(Key::Char('l'), origin::FED));
        drop(queue);
        editor.replayed(alloc::vec![Key::Char('j').code()], false);
        let queue = editor.queue.borrow();
        assert_eq!(
            queue.iter().skip(1).collect::<Vec<_>>(),
            [&released],
            "the fed key past the bound went; the released key stands"
        );
    }

    /// The queue alone says whose a released key is, so the bell and
    /// the budget sweep it by `origin` after the hand-off: what a
    /// macro fed goes with its run, what a person typed stands.
    #[test]
    fn a_bell_sweeps_the_queue_by_whose_a_released_key_is() {
        let (_rig, editor, _host, _tui) = scene("bind-released-bell");
        let mut vim = editor.vim.borrow_mut();
        vim.bind("dx", "nohlsearch");
        vim.key(tapped(Key::Char('d'), TYPED));
        vim.key(tapped(Key::Char('d'), TYPED));
        drop(vim);
        editor.spent.set(BUDGET);
        editor.tail();
        let origins = || -> Vec<u64> {
            editor.queue.borrow().iter().map(|input| input.origin).collect()
        };
        assert_eq!(origins(), [TYPED, TYPED], "a person's keys stand");
        assert!(
            editor.queue.borrow().iter().all(|input| input.released),
            "each of them a key the prefix let go"
        );

        editor.queue.borrow_mut().clear();
        let mut vim = editor.vim.borrow_mut();
        vim.key(tapped(Key::Char('d'), origin::FED));
        vim.key(tapped(Key::Char('d'), origin::FED));
        drop(vim);
        editor.tail();
        assert_eq!(origins(), [], "a macro's go with its run");
    }

    /// An origin no constant names is a key nobody typed: the budget
    /// charges it as it charges a fed one and the bell drops it with
    /// the rest of a run. Reading an unnamed number as "typed" would
    /// make the declared rule false for every value but three, and a
    /// replay that spelled one would edit for ever.
    #[test]
    fn an_origin_no_constant_names_is_charged_as_synthetic() {
        // A number no constant of the api's names.
        const OTHER: u64 = 7;
        let (_rig, editor, host, _tui) = scene("origin-unnamed");
        editor.spent.set(BUDGET - 1);
        let mut queue = editor.queue.borrow_mut();
        queue.push_back(tapped(Key::Char('x'), OTHER));
        queue.push_back(tapped(Key::Char('x'), OTHER));
        drop(queue);
        let ctx = host.own();
        while editor.step(&ctx).unwrap() {}
        assert_eq!(editor.spent.get(), BUDGET, "the first key was charged");
        assert_eq!(editor.text(), "bc\n", "and the second never ran");
        assert!(editor.queue.borrow().is_empty(), "the bound swept it");
    }

    #[test]
    fn a_key_a_failed_prefix_let_go_is_charged_no_second_time() {
        let (_rig, editor, host, _tui) = scene("bind-past-charge");
        editor.vim.borrow_mut().bind("xy", "nohlsearch");
        editor.spent.set(BUDGET - 4);
        let mut queue = editor.queue.borrow_mut();
        queue.push_back(tapped(Key::Char('x'), origin::FED));
        queue.push_back(tapped(Key::Char('p'), origin::FED));
        drop(queue);
        let ctx = host.own();
        while editor.step(&ctx).unwrap() {}
        assert_eq!(editor.text(), "bac\n", "both keys ran");
        assert_eq!(
            editor.spent.get(),
            BUDGET - 2,
            "the two fed keys, and neither of the two they let go"
        );
    }

    struct Refused<'a> {
        calls: &'a dyn Calls,
        info: Option<Rd>,
        opening: Option<Rd>,
        lookup: Option<(Rd, Error)>,
    }

    impl Calls for Refused<'_> {
        fn register(
            &self,
            driver: DriverId,
            parent: Rd,
            name: Option<&str>,
        ) -> Result<Rd, Error> {
            self.calls.register(driver, parent, name)
        }
        fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error> {
            self.calls.name(rd, name)
        }
        fn report(
            &self,
            rd: Rd,
            flags: Flags,
            apis: &[Decl],
        ) -> Result<(), Error> {
            self.calls.report(rd, flags, apis)
        }
        fn unregister(&self, rd: Rd) -> Result<(), Error> {
            self.calls.unregister(rd)
        }
        fn changed(
            &self,
            rd: Rd,
            kind: reovim_kernel_interface::Kind,
        ) -> Result<(), Error> {
            self.calls.changed(rd, kind)
        }
        fn done(
            &self,
            token: reovim_kernel_interface::Token,
            outcome: reovim_kernel_interface::Outcome,
        ) -> Result<(), Error> {
            self.calls.done(token, outcome)
        }
        fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
            self.opening.filter(|bad| *bad == rd).map_or_else(
                || self.calls.open(rd, rights),
                |_| Err(Error::Denied),
            )
        }
        fn submit(
            &self,
            op: reovim_kernel_interface::Op,
        ) -> Reply<reovim_kernel_interface::Out> {
            use reovim_kernel_interface::Op;
            let denied = Reply::err(Error::Denied);
            let blocked = self.lookup.map(|(rd, _)| rd);
            let error = self.lookup.map_or(Error::Denied, |(_, error)| error);
            let lookup = Reply::err(error);
            match op {
                Op::Info { rd } if self.info == Some(rd) => denied,
                Op::Lookup { rd, .. } if blocked == Some(rd) => lookup,
                other => self.calls.submit(other),
            }
        }
    }

    #[test]
    fn successful_write_finishes_even_if_prose_lookup_fails() {
        check_prose_failure("write-prose-denied", "", "w notes.md");
    }

    #[test]
    fn successful_write_quits_even_if_prose_lookup_fails() {
        check_prose_failure("quit-prose-denied", ":edit notes.md<CR>", "wq");
    }

    #[test]
    fn successful_write_continues_the_batch_even_if_prose_lookup_fails() {
        check_prose_failure("all-prose-denied", ":edit notes.md<CR>", "wall");
    }

    fn check_prose_failure(name: &str, open: &str, command: &str) {
        extern crate std;
        use reovim_client_region::messages;
        let rig = reovim_rig::Rig::new(name);
        rig.file("other", b"other\n");
        let host = rig.utilities();
        let editor = Editor::new();
        let plugin = editor.clone();
        let table: reovim_client::dev::Table =
            alloc::boxed::Box::new(move |_| {
                Some(("vim".into(), plugin.booted()))
            });
        let dev = reovim_client::dev::boot(
            &host,
            table,
            reovim_client::dev::Clip::none(),
            "",
            None,
            None,
            "",
        )
        .unwrap();
        let boot = editor.booted();
        let module = host.load("vim", boot.module, boot.drivers).unwrap();
        let mini = reovim_plugin_minibuffer::boot();
        host.load("minibuffer", mini.module, mini.drivers).unwrap();
        let mut tui = reovim_client_tui::Tui::open(host.clone(), dev).unwrap();
        tui.frame(80, 24).unwrap();
        let ctx = host.calls(module);
        reovim_rig::typed(&mut tui, open);
        reovim_rig::typed(&mut tui, "idraft<Esc>");
        if command == "wall" {
            reovim_rig::typed(&mut tui, ":split other<CR>ix<Esc><C-w>w");
        }
        editor.line(&ctx, command).unwrap();
        let target = editor.at(&ctx, "notes.md").unwrap().unwrap();
        let refused = Refused {
            calls: &ctx,
            info: Some(target),
            opening: None,
            lookup: None,
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while editor.writing.borrow().is_some() {
            assert!(std::time::Instant::now() < end);
            ops::since(&host.own(), 0).unwrap();
            editor.poll_save(&refused).unwrap();
            std::thread::yield_now();
        }
        assert_eq!(rig.disk("notes.md"), b"draft\n");
        assert_eq!(editor.vim.borrow().source(), Some(target));
        assert_eq!(editor.save_state.borrow().phase, "done");
        assert_eq!(editor.stay().unwrap().asked.get(), command == "wq");
        if command == "wall" {
            assert_eq!(rig.disk("other"), b"xother\n");
        }
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let notices = messages::parse(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        assert!(notices.windows(2).any(|pair| {
            pair[0].text == "written" && pair[1].text.contains("Denied")
        }));
    }

    #[test]
    fn unavailable_setting_keeps_its_row_and_its_bindings_help() {
        use reovim_client_api::chrome::keymap::Api;
        let (_rig, editor, host, mut tui) = scene("unavailable-option");
        let ctx = host.own();
        let kinetic = cell::resolve(&ctx, ROOT, "/self/dev/scrolling").unwrap();
        let refused = Refused {
            calls: &ctx,
            info: None,
            opening: Some(kinetic),
            lookup: None,
        };
        let origin = editor.stay().unwrap().window;
        let text = editor.options_text(&refused, origin).unwrap();
        assert!(text.lines().any(|line| line == "kinetic: unavailable"));
        assert!(text.lines().any(|line| line == "wrap: off"));
        editor.vim.borrow_mut().bind_with_doc(",k", "set kinetic!", "Glide");
        editor.vim.borrow_mut().bind_with_doc(",w", "set wrap!", "Wrap");
        reovim_rig::typed(&mut tui, ",");
        let hints = editor.current(&refused, origin).unwrap();
        assert!(hints.bindings.iter().any(|b| b.doc == "Glide"));
        assert!(hints.bindings.iter().any(|b| b.doc == "wrap  off → on"));
    }

    #[test]
    fn window_facts_do_not_depend_on_live_focus_queries() {
        let (_rig, editor, host, _tui) = scene("fact-focus-query");
        let ctx = host.own();
        let dev = cell::resolve(&ctx, ROOT, "/self/dev").unwrap();
        let refused = Refused {
            calls: &ctx,
            info: None,
            opening: None,
            lookup: Some((dev, Error::Denied)),
        };
        let mode = editor.stay().unwrap().cells.mode;
        assert_eq!(
            editor.read(&refused, mode.0, 0, 64),
            Reply::ok(b"normal\n".to_vec())
        );
    }

    /// The scene every case below stands on: `a` open, `b` beside it.
    fn scene(
        name: &str,
    ) -> (
        reovim_rig::Rig,
        Rc<Editor>,
        Rc<reovim_client::Host>,
        reovim_client_tui::Tui,
    ) {
        staged(reovim_rig::Rig::new(name))
    }

    /// The same scene over a text Module with room for `a` and no
    /// more: its four bytes are the whole limit, so the state a first
    /// edit would make is refused `NoSpace`.
    fn refusing(
        name: &str,
    ) -> (
        reovim_rig::Rig,
        Rc<Editor>,
        Rc<reovim_client::Host>,
        reovim_client_tui::Tui,
    ) {
        staged(reovim_rig::Rig::holding(name, b"abc\n".len()))
    }

    fn staged(
        rig: reovim_rig::Rig,
    ) -> (
        reovim_rig::Rig,
        Rc<Editor>,
        Rc<reovim_client::Host>,
        reovim_client_tui::Tui,
    ) {
        rig.file("a", b"abc\n");
        rig.file("b", b"def\n");
        let host = rig.utilities();
        let editor = Editor::new();
        let held = editor.clone();
        let table: reovim_client::dev::Table =
            alloc::boxed::Box::new(move |_| {
                Some((String::from("vim"), held.booted()))
            });
        let mut tui = reovim_rig::opened(
            &host,
            table,
            reovim_client::dev::Clip::none(),
            "",
            Some("a"),
            None,
        )
        .unwrap();
        tui.frame(80, 24).unwrap();
        (rig, editor, host, tui)
    }

    /// The Buffer refuses the state an `x` would make: the row says
    /// so, the text on the screen is what went down, nothing is left
    /// queued and the editor takes the next key.
    #[test]
    fn an_edit_the_buffer_refuses_is_a_word_and_the_editor_stands() {
        let (_rig, editor, _host, mut tui) = refusing("refused-edit");
        assert_eq!(reovim_rig::lines(&mut tui)[0], "abc");
        let step = reovim_rig::typed(&mut tui, "x");
        assert_eq!(step, reovim_client_tui::Step::Changed);
        assert_eq!(reovim_rig::said(&mut tui), "E: edit refused: no space");
        assert_eq!(reovim_rig::lines(&mut tui)[0], "abc", "the text stands");
        assert!(editor.queue.borrow().is_empty(), "the queue stood");
        // The editor is still here: the next key runs, and says its
        // own word over the refusal's.
        reovim_rig::typed(&mut tui, ":nohlsearch<CR>");
        assert_eq!(reovim_rig::lines(&mut tui)[0], "abc");
        assert_ne!(reovim_rig::said(&mut tui), "E: edit refused: no space");
    }

    /// Keys behind a refused edit do not run: the second `x` flushes
    /// what the first spliced before its own edit, and that flush is
    /// what the Buffer refuses, so the `l` behind it goes with the
    /// queue and the row keeps the refusal's word.
    #[test]
    fn the_keys_behind_a_refused_edit_go_with_the_queue() {
        let (_rig, editor, host, _tui) = refusing("refused-queue");
        let keys = ['x', 'x', 'l'].map(|c| tapped(Key::Char(c), TYPED));
        editor.queue.borrow_mut().extend(keys);
        let rd = cell::resolve(&host.own(), ROOT, "/self/vim/view").unwrap();
        ops::bytes(&host.own(), rd).unwrap();
        assert_eq!(editor.text(), "abc\n", "nothing went down");
        assert!(editor.queue.borrow().is_empty(), "a key behind it stood");
        assert_eq!(
            editor.message(),
            "E: edit refused: no space",
            "a key behind the refusal ran and said its own word"
        );
    }

    #[test]
    fn init_departure_does_not_run_queued_input_in_the_old_stay() {
        for command in ["cli", "q", "explore"] {
            let (_rig, editor, host, _tui) = scene(command);
            *editor.init.borrow_mut() = Some(String::from(command));
            editor.queue.borrow_mut().push_back(tapped(Key::Char('x'), TYPED));
            editor.framed(&host.own()).unwrap();
            assert_eq!(editor.text(), "abc\n", "{command}");
            assert!(editor.stay().unwrap().asked.get());
            assert_eq!(
                editor.queue.borrow().front(),
                Some(&tapped(Key::Char('x'), TYPED))
            );
        }
    }

    #[test]
    fn metadata_failure_does_not_schedule_a_buffer_switch() {
        let (_rig, editor, host, mut tui) = scene("macro-info-failure");
        let ctx = host.own();
        let b = cell::resolve(&ctx, ROOT, "/module/fs/root/b").unwrap();
        let refused =
            Refused { calls: &ctx, info: Some(b), opening: None, lookup: None };
        assert_eq!(
            editor.shown(&refused, b, "", true, "", ""),
            Err(Error::Denied)
        );
        assert!(!editor.stay().unwrap().leaving.get());
        tui.tick().unwrap();
        assert_eq!(reovim_rig::lines(&mut tui)[0], "abc");
    }

    #[test]
    fn clipboard_error_discards_the_remaining_run() {
        let (_rig, editor, host, mut tui) = scene("macro-clipboard-failure");
        let ctx = host.own();
        let readonly = cell::resolve(&ctx, ROOT, "/self/vim/mode").unwrap();
        editor.clip.set(Some(readonly));
        // The press its keys carry: the input the engine is running,
        // which here is one key a person typed and nothing else.
        editor.vim.borrow_mut().key(tapped(Key::Esc, TYPED));
        let run = "\"+yyx".chars().map(|c| Key::Char(c).code()).collect();
        editor.replayed(run, false);
        editor.queue.borrow_mut().push_back(tapped(Key::Char('x'), TYPED));
        tui.tick().unwrap();
        assert_eq!(editor.text(), "abc\n", "typed input behind the yank");
        assert_eq!(reovim_rig::said(&mut tui), "clipboard write: Denied");
        assert!(!editor.fed());
        assert!(editor.queue.borrow().is_empty(), "failed run was retained");
        assert_eq!(editor.step(&ctx), Ok(false));
    }

    #[test]
    fn a_refused_step_lets_go_of_a_half_held_prefix() {
        let (_rig, editor, _host, mut tui) = scene("bind-refused-held");
        editor.vim.borrow_mut().bind("dx", "nohlsearch");
        // The door that fills the clipboard is the yank itself.
        for key in reovim_plugin_vim::notation::keys("\"+yy").unwrap() {
            editor.vim.borrow_mut().key(tapped(key, TYPED));
        }
        // A clipboard write waiting on an rd the tree does not hold:
        // the step after this one fails, whatever its key.
        editor.clip.set(Some(Rd(u64::MAX)));
        editor.queue.borrow_mut().push_back(tapped(Key::Char('d'), TYPED));
        tui.tick().unwrap();
        assert_eq!(reovim_rig::said(&mut tui), "clipboard write: Invalid");

        // The `d` the prefix was holding went with the queue, so the
        // next key is itself and takes its char.
        editor.queue.borrow_mut().push_back(tapped(Key::Char('x'), TYPED));
        tui.tick().unwrap();
        assert_eq!(editor.text(), "bc\n");
    }

    fn failed_lookup(error: Error) {
        let (_rig, editor, host, mut tui) =
            scene(&format!("buffers-lookup-{error:?}"));
        let ctx = host.own();
        let cwd = editor.cwd.get().unwrap();
        let refused = Refused {
            calls: &ctx,
            info: None,
            opening: None,
            lookup: Some((cwd, error)),
        };
        editor.edited(&refused, "missing", false).unwrap();
        assert_eq!(editor.message(), format!("edit missing: {error:?}"));
        tui.tick().unwrap();
        assert_eq!(reovim_rig::lines(&mut tui)[0], "abc");
    }

    #[test]
    fn denied_edit_lookup_is_not_a_missing_file() {
        failed_lookup(Error::Denied);
    }

    #[test]
    fn busy_edit_lookup_is_not_a_missing_file() {
        failed_lookup(Error::Busy);
    }
}
