#![no_std]
#![forbid(unsafe_code)]
//! The tui: one region of a terminal, laid out from `/self/dev`.
//!
//! It knows no Plugin, no table and no name. A key is one write of
//! `/self/dev/input/keyboard`; a frame is one read of
//! `/self/dev/windows/0/view`, which the Client's own Driver routes to
//! whichever Plugin holds the region; a size it has not written goes to
//! `/self/dev/windows/0/size` before that read; and the code it leaves
//! with is what `/self/dev/exit` holds.
//!
//! What it does with the View is the whole of its work: the View names
//! the rd it is in the bytes of, and the tui keeps its own copy of
//! those bytes, watches them, and lays the View's cursor and spans out
//! over them in screen cells. It sees neither a link nor a terminal.

extern crate alloc;

mod chrome;
mod layout;
mod paging;
mod presentation;
mod rows;
mod signs;
mod theme;
mod view_options;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use reovim_client::{Host, HostCalls, LOCAL_BASE, ROOT, SELF};
use reovim_client_api::{BAR, Key, NONE, display, looks, open, window};
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd, Rights};
use reovim_sdk::{cell, decode, encode, look, ops, sgr};
use reovim_syntax_api::view as syntax;
use reovim_text_api::{history, pages};

/// The cells a char takes: the declarations', drawn on here and by the
/// app above.
pub use reovim_client_api::width;

/// Bytes asked for per read of a cell of `dev`, which holds a record or
/// a short line of text.
const CHUNK: u32 = 64 * 1024;

/// What a key or a tick did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Same,
    /// Draw again.
    Changed,
    /// Leave with this exit code: 0 says use the file.
    Quit(u8),
}

/// What to draw, in screen cells.
///
/// Visible rows, including chrome and the styled status row, with tabs
/// expanded to their stops and wide characters taking two cells. The
/// cursor is (row, cell); `runs` uses each line's byte offsets and resolved
/// looks, as `display::Line` does. `status` retains the plain status text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub lines: Vec<String>,
    pub cursor: (u16, u16),
    /// The cursor's shape, `BLOCK` or `BAR`, for the app to set on the
    /// terminal: the cell it names is the one it is drawn over, or the
    /// one it stands before.
    pub shape: u64,
    /// Every row's runs, aligned with `lines`: a later one on top of
    /// what it covers, resolved against the theme already, so what
    /// `drew` writes and the app paints needs none. What a meaning
    /// means is the theme's, which is asked here and nowhere else.
    pub runs: Vec<Vec<display::Run>>,
    pub status: String,
}

/// The name of a Buffer over nothing, as nvim shows it.
const UNNAMED: &str = "[No Name]";
/// The size it takes the terminal for until the app has drawn once.
const FIRST: (u16, u16) = (80, 24);

/// The cells of `/self/dev` the tui holds open for as long as it runs.
struct Cells {
    keyboard: Handle,
    size: Handle,
    exit: Handle,
    ask: Handle,
    view: Handle,
    display: Handle,
    /// `display/0/info/rows` and `.../cols`: the terminal's own size,
    /// written whenever it changes, beside the region's `size`.
    rows: Handle,
    cols: Handle,
}

impl Cells {
    /// Each of them opened once, with the right the tui needs of it.
    fn of(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let at = |path: &str| cell::resolve(ctx, dev, path);
        Ok(Self {
            keyboard: ctx.open(at("input/keyboard")?, Rights::WRITE)?,
            size: ctx.open(at("windows/0/size")?, Rights::WRITE)?,
            exit: ctx.open(at("exit")?, Rights::READ)?,
            ask: ctx.open(at("windows/0/ask")?, Rights::READ)?,
            view: ctx.open(at("windows/0/view")?, Rights::READ)?,
            display: ctx.open(at("display/0/text")?, Rights::WRITE)?,
            rows: ctx.open(at("display/0/info/rows")?, Rights::WRITE)?,
            cols: ctx.open(at("display/0/info/cols")?, Rights::WRITE)?,
        })
    }
}

/// The rd a View named, laid out here: the handle the tui reads and
/// watches it through, what that rd is over once it is over anything,
/// its bytes as the tui last read them, where its history stands, and
/// the `looks` Driver of every Plugin that decorates it.
struct Laid {
    rd: Rd,
    h: Handle,
    source: Option<(Rd, Handle)>,
    text: String,
    line_count: usize,
    paging: Option<paging::Window>,
    head: u64,
    published: u64,
    history: bool,
    /// One per Plugin serving looks over this rd, each opened READ.
    looks: Vec<(Rd, Handle)>,
}

/// Per-frame service times, each `[wall_ns, thread_cpu_ns]`.
///
/// Tokens and looks are disjoint; parsing can occur within either.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameTiming {
    /// Token reads and conversion to display runs.
    pub tokens: [u64; 2],
    /// Reads of the looks provider selected by the hosted adapter.
    pub looks: [u64; 2],
}

#[derive(Clone, Copy)]
enum Timed {
    Tokens,
    Looks,
}

/// One region of a terminal over `/self/dev`.
pub struct Tui {
    host: Rc<Host>,
    cells: Cells,
    /// The last View, and the bytes it came in: a read that gives the
    /// same bytes is nothing to draw.
    shown: Option<window::View>,
    bytes: Vec<u8>,
    /// What the region was opened with, as `windows/0/ask` says now.
    ask: open::Ask,
    /// What the View last named, opened and watched here.
    laid: Option<Laid>,
    /// What the status row calls the region.
    name: String,
    /// The size `frame` was last asked for.
    size: (u16, u16),
    main_rows: u16,
    chrome: chrome::Chrome,
    options: view_options::Options,
    theme: theme::Theme,
    layout: Rc<layout::Layout>,
    /// The size `display/0/info` was last told, `None` until it has
    /// been: the display's own facts, told on the first frame and
    /// whenever the terminal's size moves, not on `self.size`, which
    /// is the region's and starts already at what it assumes.
    told: Option<(u16, u16)>,
    /// The View, the text or the revisions moved since the last step.
    moved: bool,
    syntax_pending: Cell<bool>,
    timing_clock: Option<fn() -> Option<[u64; 2]>>,
    timing: Cell<Option<FrameTiming>>,
    timing_looks: Option<Rd>,
    /// Where this Client stands in the one stream of events, which the
    /// Host numbers for both sides.
    cursor: u64,
}

impl Tui {
    /// Enable per-frame service timing with a hosted wall/thread-CPU clock.
    ///
    /// A failed clock invalidates that frame's timing. Disabled by default;
    /// the ordinary path reads no clock. The callback must not perform I/O.
    pub const fn trace_frames(
        &mut self,
        clock: fn() -> Option<[u64; 2]>,
        looks: Rd,
    ) {
        self.timing_clock = Some(clock);
        self.timing_looks = Some(looks);
    }

    /// The last frame's nested timings, or `None` if disabled or failed.
    #[must_use]
    pub const fn frame_timing(&self) -> Option<FrameTiming> {
        self.timing.get()
    }

    fn timed_looks<T>(&self, rd: Rd, f: impl FnOnce() -> T) -> T {
        if self.timing_looks == Some(rd) {
            self.timed(Timed::Looks, f)
        } else {
            f()
        }
    }

    fn timed<T>(&self, stage: Timed, f: impl FnOnce() -> T) -> T {
        let Some(clock) = self.timing_clock else { return f() };
        let start = clock();
        let result = f();
        self.timing.set(timing_added(self.timing.get(), stage, start, clock()));
        result
    }

    /// The region of the `/self/dev` at `dev`, ready to draw.
    ///
    /// The cells it writes and reads are opened once and held: the
    /// keyboard, the region's size, its ask and its view, and the exit
    /// code. The first Plugin comes of the first read of the view,
    /// which is this one.
    ///
    /// # Errors
    /// What the Client says.
    pub fn open(host: Rc<Host>, dev: Rd) -> Result<Self, Error> {
        let layout = layout::Layout::install(&host, dev)?;
        let cells = Cells::of(&host.own(), dev)?;
        let chrome = chrome::Chrome::open(&host.own(), dev)?;
        let options = view_options::Options::open(&host.own(), dev)?;
        let theme = theme::Theme::open(&host.own(), dev)?;
        // A Plugin's home coming under `/self` is a `looks` Driver a
        // later frame reads, so the tui watches its own root for as
        // long as it runs and never closes that watch.
        let _watching = ops::watch(&host.own(), SELF)?;
        let mut tui = Self {
            host,
            cells,
            shown: None,
            bytes: Vec::new(),
            ask: open::Ask {
                target: NONE,
                plugin: String::new(),
                name: String::new(),
                line: 0,
                locator: String::new(),
            },
            laid: None,
            name: String::from(UNNAMED),
            size: FIRST,
            main_rows: FIRST.1 - 1,
            chrome,
            options,
            theme,
            layout,
            told: None,
            moved: false,
            syntax_pending: Cell::new(false),
            timing_clock: None,
            timing: Cell::new(None),
            timing_looks: None,
            cursor: 0,
        };
        tui.stepped()?;
        // What the Plugin's own opening left on the watched rds is
        // already in the text read with them.
        tui.since()?;
        tui.moved = false;
        Ok(tui)
    }

    /// The one door its ops go through, taken for the statement that
    /// makes one, as the Host's own borrow rule asks.
    fn ctx(&self) -> HostCalls<'_> {
        self.host.own()
    }

    /// The rd laid out now: what the last View named.
    #[must_use]
    pub fn over(&self) -> Option<Rd> {
        self.laid.as_ref().map(|laid| laid.rd)
    }

    /// One key appended to the keyboard, and the frame after it, so a
    /// key costs no frame of latency.
    ///
    /// # Errors
    /// What the Client says.
    pub fn key(&mut self, key: Key) -> Result<Step, Error> {
        let code = key.code().to_le_bytes().to_vec();
        ops::write(&self.ctx(), self.cells.keyboard, 0, code)?;
        self.stepped()
    }

    /// One step with nothing typed: what happened, and the frame.
    ///
    /// # Errors
    /// `Gone` once what is laid out is gone; otherwise what the Client
    /// says.
    pub fn tick(&mut self) -> Result<Step, Error> {
        self.stepped()
    }

    /// Milliseconds until the next chrome expiry, capped by the host's
    /// normal poll wait. An expired deadline returns zero.
    ///
    /// ```no_run
    /// # use reovim_client_tui::Tui;
    /// # use reovim_kernel_interface::Error;
    /// fn wait(tui: &Tui) -> Result<u64, Error> { tui.wait_ms(20) }
    /// ```
    ///
    /// # Errors
    /// Failure to read the local Host clock.
    pub fn wait_ms(&self, maximum: u64) -> Result<u64, Error> {
        self.chrome.wait_ms(&self.ctx(), maximum)
    }

    /// What to draw for `cols` by `rows`: the View laid out over the
    /// tui's own copy of the text it names. A size the region has not
    /// been written reaches it first, so the Plugin can move the View.
    ///
    /// # Errors
    /// What the Client says.
    pub fn frame(&mut self, cols: u16, rows: u16) -> Result<Frame, Error> {
        self.timing.set(self.timing_clock.map(|_| FrameTiming::default()));
        let height = self.chrome.height(rows);
        let host = self.host.clone();
        self.chrome.size(&host.own(), cols, rows)?;
        if (cols, rows) != self.size || height != self.main_rows {
            self.size = (cols, rows);
            self.main_rows = height;
            let size =
                window::Size { cols: u64::from(cols), rows: u64::from(height) };
            ops::write(&self.ctx(), self.cells.size, 0, encode(&size))?;
            self.stepped()?;
        }
        if self.told != Some((cols, rows)) {
            self.told = Some((cols, rows));
            // The display's own facts: the whole terminal, not the
            // region's, told on this frame, the first, or a resize.
            let line = |n: u16| format!("{n}\n").into_bytes();
            ops::write(&self.ctx(), self.cells.rows, 0, line(rows))?;
            ops::write(&self.ctx(), self.cells.cols, 0, line(cols))?;
        }
        self.page_refresh()?;
        let mut frame = self.laid_out(cols, height.saturating_add(1));
        if rows == 1 {
            frame.status.clear();
        }
        if self.chrome.top(rows) > 0 {
            let line =
                self.chrome.drawn("bufferline", cols, &self.theme.values);
            frame.lines.insert(0, line.text);
            frame.runs.insert(0, line.runs);
            frame.cursor.0 += 1;
        }
        self.chrome.compose(&mut frame, cols, rows, &self.theme.values);
        self.drew(&frame, rows)?;
        Ok(frame)
    }

    /// The frame written into `display/0/text`, so that whoever reads
    /// that cell — another Client above all — sees what this terminal
    /// shows. One write a drawn frame, its cells turned to the bytes
    /// of each line's own text.
    fn drew(&self, frame: &Frame, rows: u16) -> Result<(), Error> {
        let lines = frame
            .lines
            .iter()
            .zip(&frame.runs)
            .map(|(text, runs)| display::Line {
                text: text.clone(),
                runs: runs.clone(),
            })
            .collect();
        let cursor = frame.lines.get(usize::from(frame.cursor.0));
        let col =
            byte_at_cell(cursor.map_or("", String::as_str), frame.cursor.1);
        let screen = display::Screen {
            rows: u64::from(rows.max(1)),
            row: u64::from(frame.cursor.0),
            col: as64(col),
            shape: frame.shape,
            lines,
            status: frame.status.clone(),
        };
        ops::write(&self.ctx(), self.cells.display, 0, encode(&screen))?;
        Ok(())
    }

    /// One step: the region's view read, which is the frame of the
    /// Plugin holding it, then what that left on the watched rds, then
    /// the rd the View names laid out.
    fn stepped(&mut self) -> Result<Step, Error> {
        // Drain before any Plugin reads its subscriptions in this frame.
        let _events = ops::since(&self.ctx(), self.cursor)?;
        let wire = self.host.wire().link().messages;
        self.viewed()?;
        let remote =
            self.shown.as_ref().is_some_and(|view| view.over.0 < LOCAL_BASE);
        // Remote mutations notify through the wire; local drafts announce
        // their changes locally without a second drain.
        if remote && self.host.wire().link().messages != wire {
            let _events = ops::since(&self.ctx(), self.cursor)?;
        }
        let held = ops::read(&self.ctx(), self.cells.exit, 0, CHUNK)?;
        if !held.is_empty() {
            let text = core::str::from_utf8(&held).unwrap_or("0");
            return Ok(Step::Quit(text.trim().parse().unwrap_or(0)));
        }
        let events = self.after()?;
        self.settled()?;
        let host = self.host.clone();
        self.moved |= self.chrome.update(&host.own(), &events)?;
        self.moved |= self.options.update(&host.own(), &events)?;
        self.moved |= self.theme.update(&host.own(), &events)?;
        let moved =
            core::mem::take(&mut self.moved) || self.syntax_pending.get();
        Ok(if moved { Step::Changed } else { Step::Same })
    }

    /// The view read whole, which is one frame of the Plugin holding
    /// the region. A region no Plugin holds reads empty and what was
    /// drawn stands.
    fn viewed(&mut self) -> Result<(), Error> {
        let bytes = ops::whole(&self.ctx(), self.cells.view)?;
        if bytes.is_empty() || bytes == self.bytes {
            return Ok(());
        }
        self.shown = Some(decode(&bytes)?);
        self.bytes = bytes;
        self.moved = true;
        Ok(())
    }

    /// The events drained: the laid text read again on a Modify or an
    /// Overflow, and the revisions and the name after it.
    fn after(&mut self) -> Result<Vec<Event>, Error> {
        let (events, cursor) = self.host.events(self.cursor);
        self.cursor = cursor;
        if events.is_empty() {
            return Ok(events);
        }
        // A new View owns the next layout. Events from its departed
        // draft must not refresh or retire the replacement.
        let replaced = self.shown.as_ref().is_some_and(|view| {
            view.over != NONE && self.over() != Some(view.over)
        });
        if replaced {
            return Ok(events);
        }
        self.reread(&events)?;
        self.relook(&events)?;
        if let Some(laid) = &self.laid {
            self.moved |= events
                .iter()
                .any(|event| laid.looks.iter().any(|&(rd, _)| rd == event.rd));
        }
        self.refresh()?;
        Ok(events)
    }

    /// What happened on the watched rds since the last ask, the cursor
    /// moved on: one stream over both sides, the Host numbering it.
    fn since(&mut self) -> Result<Vec<Event>, Error> {
        let (events, cursor) = ops::since(&self.ctx(), self.cursor)?;
        self.cursor = cursor;
        Ok(events)
    }

    /// What the region says of itself now: the ask it was opened with,
    /// which names it, and the rd the View names laid out.
    fn settled(&mut self) -> Result<(), Error> {
        let bytes = ops::read(&self.ctx(), self.cells.ask, 0, CHUNK)?;
        let ask: open::Ask = decode(&bytes)?;
        let changed = ask != self.ask;
        self.ask = ask;
        // Retired child sources cannot supply the replacement's name.
        self.lay()?;
        if changed {
            self.name = self.named()?;
        }
        Ok(())
    }

    /// The tui's own copy of the laid text, read again when the events
    /// say it moved: a Modify on it or on what it is over, or a ring
    /// that overflowed past the tui. Its going is the end of the
    /// editor.
    fn reread(&mut self, events: &[Event]) -> Result<(), Error> {
        let Some(laid) = &self.laid else { return Ok(()) };
        let (rd, h) = (laid.rd, laid.h);
        let source = laid.source.map(|(source, _)| source);
        let on = |rd: Rd, kind: Kind| {
            events.iter().any(|e| e.rd == rd && e.kind == kind)
        };
        if on(rd, Kind::Gone) {
            return Err(Error::Gone);
        }
        // Overflow: the ring moved past us, so everything is read again.
        let overflow = events.iter().any(|e| e.kind == Kind::Overflow);
        let over = source.is_some_and(|source| on(source, Kind::Modify));
        if !overflow && !on(rd, Kind::Modify) && !over {
            return Ok(());
        }
        if laid.paging.is_some() {
            return self.page_refresh();
        }
        let bytes = ops::whole(&self.ctx(), h)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if let Some(laid) = &mut self.laid {
            self.moved |= text != laid.text;
            laid.line_count = view_options::line_count(&text);
            laid.text = text;
        }
        Ok(())
    }

    /// The looks Drivers found again once a Plugin's home came under
    /// `/self`: one that registered after the lay-on is read from the
    /// next frame on, and a frame with another Plugin's looks in it is
    /// a frame to draw.
    fn relook(&mut self, events: &[Event]) -> Result<(), Error> {
        let came = |e: &Event| {
            (e.rd == SELF && e.kind == Kind::Create) || e.kind == Kind::Gone
        };
        let Some(rd) = self.over().filter(|_| events.iter().any(came)) else {
            return Ok(());
        };
        let found = looks_of(&self.ctx(), rd)?;
        let Some(laid) = &mut self.laid else { return Ok(()) };
        let before = core::mem::replace(&mut laid.looks, found);
        let held: Vec<Handle> = before.into_iter().map(|(_, h)| h).collect();
        ops::shut(&self.ctx(), &held);
        self.moved = true;
        Ok(())
    }

    /// The rd the View names, laid out: opened READ, watched, read,
    /// and what was laid before closed. A View over what is laid
    /// already leaves it where it is.
    fn lay(&mut self) -> Result<(), Error> {
        let named = self.shown.as_ref().map(|view| view.over);
        let Some(rd) = named else { return Ok(()) };
        if rd == NONE || self.over() == Some(rd) {
            return Ok(());
        }
        let view = self.shown.as_ref().ok_or(Error::Invalid)?;
        let laid = lay_on(&self.ctx(), rd, view, usize::from(self.main_rows))?;
        if let Some(before) = self.laid.replace(laid) {
            unlay(&self.ctx(), &before)?;
        }
        self.moved = true;
        // The name first: it is what takes the source, which the
        // revisions after it then see.
        self.name = self.named()?;
        self.refresh()
    }

    /// Head and published from `tree`, and the name the region goes by
    /// now: a `:w NAME` on a Buffer over nothing gives it one.
    fn refresh(&mut self) -> Result<(), Error> {
        let Some(laid) = &self.laid else { return Ok(()) };
        if !laid.history {
            return Ok(());
        }
        let (h, over) = (laid.h, laid.source.is_some());
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let tree = history::Call(&mut ctx, h).tree()?;
        if let Some(laid) = &mut self.laid {
            let moved =
                (tree.head, tree.published) != (laid.head, laid.published);
            self.moved |= moved;
            (laid.head, laid.published) = (tree.head, tree.published);
        }
        // What is laid out may have taken a source since.
        if !over {
            self.name = self.named()?;
        }
        Ok(())
    }

    /// What the region goes by: the name of what the laid rd is over,
    /// else the name of the rd the region was opened on, else the name
    /// it was opened with, else `[No Name]`.
    fn named(&mut self) -> Result<String, Error> {
        if let Some(source) = self.source()? {
            return name_of(&self.ctx(), source);
        }
        if self.ask.target != NONE {
            return name_of(&self.ctx(), self.ask.target);
        }
        let opened =
            (!self.ask.name.is_empty()).then(|| own_name(&self.ask.name));
        Ok(String::from(opened.unwrap_or(UNNAMED)))
    }

    /// What the laid rd is over, once it is over anything: its
    /// `source` child, read once and watched from then on, as a
    /// Buffer opened over a file is.
    fn source(&mut self) -> Result<Option<Rd>, Error> {
        let Some(laid) = &self.laid else { return Ok(None) };
        if let Some((source, _)) = laid.source {
            return Ok(Some(source));
        }
        let Ok(child) = ops::lookup(&self.ctx(), laid.rd, "source") else {
            return Ok(None);
        };
        let held = ops::bytes(&self.ctx(), child)?;
        let source: Rd = decode(&held)?;
        let watched = ops::watch(&self.ctx(), source)?;
        if let Some(laid) = &mut self.laid {
            laid.source = Some((source, watched));
        }
        self.moved = true;
        Ok(Some(source))
    }

    /// The bytes the View is in, as the tui last read them; nothing
    /// before the first View.
    fn origin(&self) -> usize {
        self.laid
            .as_ref()
            .and_then(|laid| laid.paging.as_ref())
            .map_or(0, |page| page.origin)
    }

    fn first_line(&self) -> usize {
        self.laid
            .as_ref()
            .and_then(|laid| laid.paging.as_ref())
            .map_or(0, |page| page.first)
    }

    fn local_at(&self, at: u64) -> usize {
        at_of(at).saturating_sub(self.origin())
    }

    fn page_refresh(&mut self) -> Result<(), Error> {
        let Some(laid) = &self.laid else { return Ok(()) };
        let Some(held) = &laid.paging else { return Ok(()) };
        let Some(view) = &self.shown else { return Ok(()) };
        let host = self.host.clone();
        let own = host.own();
        let mut ctx: &dyn Calls = &own;
        let height = usize::from(self.main_rows).max(1);
        let shape = pages::Call(&mut ctx, laid.h).snapshot()?;
        if !paging::needed(held, &shape, view, height) {
            return Ok(());
        }
        let (page, text) = paging::read(ctx, laid.h, view, height)?;
        if let Some(laid) = &mut self.laid {
            laid.line_count = page.total.max(1);
            laid.text = text;
            laid.paging = Some(page);
        }
        self.moved = true;
        Ok(())
    }

    fn text(&self) -> &str {
        self.laid.as_ref().map_or("", |laid| laid.text.as_str())
    }

    /// Ask the Client cache only after the visible text has been refreshed.
    /// Captures live for this frame; generation checks belong to the cache.
    fn tokens(&self, bytes: &[(usize, usize)]) -> Vec<(u64, display::Run)> {
        let Some(laid) = &self.laid else { return Vec::new() };
        let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
            return Vec::new();
        };
        let ctx = self.ctx();
        let Ok(rd) = ops::lookup(&ctx, laid.rd, "tokens") else {
            return Vec::new();
        };
        let Ok(h) = ctx.open(rd, Rights::READ) else { return Vec::new() };
        let range = syntax::Range {
            from: as64(first.0 + self.origin()),
            to: as64(last.1 + self.origin()),
        };
        let mut calls: &dyn Calls = &ctx;
        let answer = syntax::Call(&mut calls, h).tokens(range);
        let _ = ops::close(&ctx, h);
        let Ok(tokens) = answer else { return Vec::new() };
        self.syntax_pending.set(self.syntax_pending.get() || !tokens.settled);
        tokens
            .items
            .iter()
            .filter_map(|capture| token(capture, &self.theme.values))
            .filter_map(|(priority, mut run)| {
                run.from = run.from.checked_sub(self.origin() as u64)?;
                run.to = run.to.checked_sub(self.origin() as u64)?;
                Some((priority, run))
            })
            .collect()
    }

    /// The looks every Plugin serves over the laid rd for the bytes the
    /// rows `bytes` hold, sorted by `priority` ascending: the viewport
    /// and no more, to paint under the View's own spans.
    ///
    /// A Driver that answers with an error is left out of this frame
    /// and asked again at the next, its trouble said in the log: a
    /// decoration is nobody's reason to lose a frame.
    fn looks(&self, bytes: &[(usize, usize)]) -> Vec<looks::Look> {
        let Some(laid) = self.laid.as_ref() else { return Vec::new() };
        let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
            return Vec::new();
        };
        let range = looks::Range {
            from: as64(first.0 + self.origin()),
            to: as64(last.1 + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            let answer = self.timed_looks(rd, || self.runs(h, range.clone()));
            match answer {
                Ok(runs) => found.extend(local_looks(runs, self.origin())),
                Err(error) => self.grumbled(rd, error),
            }
        }
        found.sort_by_key(|look| look.priority);
        found
    }

    /// Complete virtual rows for the prospective source viewport.
    fn lines(&self, bytes: &[(usize, usize)]) -> Vec<looks::Virtual> {
        let Some(laid) = &self.laid else { return Vec::new() };
        let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
            return Vec::new();
        };
        let to = if last.1 + 1 == self.text().len() {
            self.text().len()
        } else {
            last.1
        };
        let range = looks::Range {
            from: as64(first.0 + self.origin()),
            to: as64(to + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            let answer = self.virtuals(rd, h, range.clone());
            match answer {
                Ok(lines) => self.valid_lines(rd, &range, lines, &mut found),
                Err(Error::Unsupported) => (),
                Err(error) => self.grumbled(rd, error),
            }
        }
        found.sort_by_key(|line| (line.at, line.priority));
        found
    }

    fn virtuals(
        &self,
        rd: Rd,
        h: Handle,
        range: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        let own = self.ctx();
        let mut ctx: &dyn Calls = &own;
        self.timed_looks(rd, || looks::Call(&mut ctx, h).lines(range))
    }

    fn valid_lines(
        &self,
        rd: Rd,
        range: &looks::Range,
        lines: Vec<looks::Virtual>,
        found: &mut Vec<looks::Virtual>,
    ) {
        let valid = |line: &looks::Virtual| {
            let at = self.local_at(line.at);
            (range.from..=range.to).contains(&line.at)
                && self.text().is_char_boundary(at)
                && !line.text.chars().any(|c| c.is_control() && c != '\t')
        };
        let invalid = lines.iter().any(|line| !valid(line));
        found.extend(lines.into_iter().filter(valid).map(|mut line| {
            line.at = line.at.saturating_sub(self.origin() as u64);
            line.at -= u64::from(
                line.at == as64(self.text().len())
                    && self.text().ends_with('\n'),
            );
            line
        }));
        if invalid {
            self.grumbled(rd, Error::Invalid);
        }
    }

    /// `runs` of one looks Driver, through the handle held on it.
    fn runs(
        &self,
        h: Handle,
        range: looks::Range,
    ) -> Result<Vec<looks::Look>, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        match looks::Call(&mut ctx, h).runs(range) {
            Ok(runs) => {
                self.syntax_pending
                    .set(self.syntax_pending.get() || !runs.settled);
                Ok(runs.items)
            }
            Err(Error::Busy) => {
                self.syntax_pending.set(true);
                Err(Error::Busy)
            }
            Err(error) => Err(error),
        }
    }

    /// One looks Driver's trouble, in the log at `debug`; the frame
    /// goes out without it and the next one asks it again.
    fn grumbled(&self, rd: Rd, error: Error) {
        let said = format!("<7>looks rd={} {error:?}", rd.0);
        let ctx = self.ctx();
        let Ok(log) = cell::resolve(&ctx, ROOT, "/sys/log") else { return };
        let _ = ops::put(&ctx, log, said.into_bytes());
    }

    fn status_row(&self, cols: u16, cursor: usize, word: &str) -> String {
        if self.chrome.attached() {
            return self.chrome.line("statusline", cols);
        }
        // shortcut: fallback while neither passive bar is attached.
        self.status(cursor, word)
    }

    /// The status row: the name, where the cursor is, the revision and
    /// whether it is written, then the Plugin's own word.
    fn status(&self, cursor: usize, word: &str) -> String {
        let text = self.text();
        let before = &text[..boundary(text, cursor)];
        let line = self.first_line() + before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        let (head, published) = self
            .laid
            .as_ref()
            .map_or((0, 0), |laid| (laid.head, laid.published));
        let mark = if head == published { "" } else { "[+]" };
        let revision = if self.laid.as_ref().is_some_and(|laid| !laid.history) {
            String::from("[readonly]")
        } else {
            format!("r{head}{mark}")
        };
        format!("{}  {line}:{}  {revision}   {word}", self.name, column + 1)
    }
}

fn virtual_rows(
    frame: &mut Frame,
    lines: &[looks::Virtual],
    width: usize,
    height: usize,
    theme: &sgr::Theme,
) {
    for line in lines.iter().take(height - frame.lines.len()) {
        virtual_row(frame, line, width, theme);
    }
}

fn anchored<'a>(
    lines: &'a [looks::Virtual],
    row: &rows::Row,
) -> &'a [looks::Virtual] {
    let first = lines.partition_point(|line| at_of(line.at) < row.at);
    let last = lines.partition_point(|line| {
        at_of(line.at) < row.end || row.last && at_of(line.at) == row.end
    });
    &lines[first..last]
}

/// Drop source rows until output above the cursor fits beside it.
fn visible_top(
    rows: &[rows::Row],
    lines: &[looks::Virtual],
    cursor: usize,
    height: usize,
) -> usize {
    let on = rows::containing(rows, cursor);
    let costs: Vec<usize> =
        rows[..on].iter().map(|row| 1 + anchored(lines, row).len()).collect();
    let mut row: usize = costs.iter().sum();
    let mut first = 0;
    while row >= height {
        row -= costs[first];
        first += 1;
    }
    first
}

fn virtual_row(
    frame: &mut Frame,
    line: &looks::Virtual,
    width: usize,
    theme: &sgr::Theme,
) {
    let text = shown(&line.text, width);
    let style = look::over(crate::theme::normal(theme), theme.look(line.style));
    let runs = if style == 0 || text.is_empty() {
        Vec::new()
    } else {
        vec![display::Run { from: 0, to: as64(text.len()), style }]
    };
    frame.lines.push(text);
    frame.runs.push(runs);
}

/// Theme metadata and unknown names never erase an overlapping capture.
fn token(
    capture: &syntax::Capture,
    theme: &sgr::Theme,
) -> Option<(u64, display::Run)> {
    let style = theme.capture(&capture.kind);
    let to = capture.at.checked_add(capture.len)?;
    (style != 0).then_some((
        u64::from(capture.priority),
        display::Run { from: capture.at, to, style },
    ))
}

/// `rd` as the tui lays a View out over it: opened READ, watched, and
/// read whole.
fn lay_on(
    ctx: &dyn Calls,
    rd: Rd,
    view: &window::View,
    height: usize,
) -> Result<Laid, Error> {
    let apis = ops::info(ctx, rd)?.apis;
    let history = apis.contains(&history::decl().hash());
    let h = ops::watch(ctx, rd)?;
    let (paging, text) = if apis.contains(&pages::hash()) {
        let (paging, text) = paging::read(ctx, h, view, height.max(1))?;
        (Some(paging), text)
    } else {
        (None, String::from_utf8_lossy(&ops::whole(ctx, h)?).into_owned())
    };
    let looks = looks_of(ctx, rd)?;
    Ok(Laid {
        rd,
        h,
        source: None,
        line_count: paging.as_ref().map_or_else(
            || view_options::line_count(&text),
            |page| page.total.max(1),
        ),
        paging,
        text,
        head: 0,
        published: 0,
        history,
        looks,
    })
}

/// Every `looks` Driver over `rd`, each opened READ: the child named
/// as `rd` is under a Plugin's home, offering that api.
///
/// The Kernel checked the declaration when the Driver reported it and
/// keeps its hash in the rd's own `Info`, so one `Op::Info` — the read
/// `stat` makes — is the whole test, and a name that offers no `looks`
/// is passed over. So is one that will not open: a decoration the tui
/// cannot read is a decoration that is not there.
fn looks_of(ctx: &dyn Calls, rd: Rd) -> Result<Vec<(Rd, Handle)>, Error> {
    let Some(name) = ops::info(ctx, rd)?.name else { return Ok(Vec::new()) };
    let mut found = Vec::new();
    for home in ops::children(ctx, SELF)? {
        let Some(node) = serving(ctx, home, &name) else { continue };
        let Ok(h) = ops::watch(ctx, node) else { continue };
        found.push((node, h));
    }
    Ok(found)
}

/// The `looks` node the Plugin at `home` serves over the rd named
/// `name`, where it serves one.
fn serving(ctx: &dyn Calls, home: Rd, name: &str) -> Option<Rd> {
    let over = ops::lookup(ctx, home, name).ok()?;
    let node = ops::lookup(ctx, over, "looks").ok()?;
    let offers = ops::info(ctx, node).ok()?.apis;
    offers.contains(&looks::hash()).then_some(node)
}

/// What was laid out before, let go: its handle and the one on what it
/// was over.
fn unlay(ctx: &dyn Calls, laid: &Laid) -> Result<(), Error> {
    let held: Vec<Handle> = laid.looks.iter().map(|&(_, h)| h).collect();
    ops::shut(ctx, &held);
    if let Some((_, watched)) = laid.source {
        ops::close(ctx, watched)?;
    }
    ops::close(ctx, laid.h)
}

/// The name of `rd` under its parent, empty for the root.
fn name_of(ctx: &dyn Calls, rd: Rd) -> Result<String, Error> {
    Ok(ops::info(ctx, rd)?.name.unwrap_or_default())
}

/// What a file under the root goes by on its own: the last segment of
/// `path`, which is the name its rd has under its directory.
fn own_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A byte of the laid rd as an index, however far the Plugin put it.
fn at_of(at: u64) -> usize {
    usize::try_from(at).unwrap_or(usize::MAX)
}

/// A count as a cell, however far it goes.
fn cell(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

/// A count as the wire's own `u64`, however far it goes.
fn as64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// `at` back to a char boundary of `text`, and not past its end: what
/// the Plugin points at, whatever byte it named.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The runs of a row whose cells look like `kept`, the last of those
/// the newline's: equal neighbours coalesced, in the bytes of `text`.
fn coalesced(text: &str, kept: &[u64]) -> Vec<display::Run> {
    let cells = kept.len() - 1;
    let mut runs = Vec::new();
    let mut at = 0;
    while at < kept.len() {
        let look = kept[at];
        let changed = kept[at..].iter().position(|&next| next != look);
        let end = changed.map_or(kept.len(), |n| at + n);
        if look != 0 {
            let newline = usize::from(end > cells);
            let from = byte_at_cell(text, cell(at));
            let to = byte_at_cell(text, cell(end.min(cells))) + newline;
            runs.push(display::Run {
                from: as64(from),
                to: as64(to),
                style: look,
            });
        }
        at = end;
    }
    runs
}

/// The byte index in `line` where screen cell `cell` starts, or its
/// end where `line` holds fewer.
fn byte_at_cell(line: &str, cell: u16) -> usize {
    let mut cells = 0;
    for (at, c) in line.char_indices() {
        if cells >= usize::from(cell) {
            return at;
        }
        cells += width(c);
    }
    line.len()
}

/// `line` as the terminal shows it in `width` cells: a tab as the
/// spaces to its stop, a wide char kept whole or left out at the edge.
fn shown(line: &str, width: usize) -> String {
    let mut out = String::new();
    let mut cell = 0;
    for c in line.chars() {
        let next = next_cell(cell, c);
        if next > width {
            break;
        }
        match c {
            '\t' => out.extend(core::iter::repeat_n(' ', next - cell)),
            c => out.push(c),
        }
        cell = next;
    }
    out
}

/// The screen cell after `c` drawn at `cell`: a tab reaches the next
/// stop of eight, a wide char two cells on.
const fn next_cell(cell: usize, c: char) -> usize {
    if c == '\t' { cell / 8 * 8 + 8 } else { cell + width(c) }
}

fn timing_added(
    timing: Option<FrameTiming>,
    stage: Timed,
    start: Option<[u64; 2]>,
    end: Option<[u64; 2]>,
) -> Option<FrameTiming> {
    let (mut timing, start, end) = (timing?, start?, end?);
    let part = match stage {
        Timed::Tokens => &mut timing.tokens,
        Timed::Looks => &mut timing.looks,
    };
    part[0] = part[0].checked_add(end[0].checked_sub(start[0])?)?;
    part[1] = part[1].checked_add(end[1].checked_sub(start[1])?)?;
    Some(timing)
}

fn local_looks(runs: Vec<looks::Look>, origin: usize) -> Vec<looks::Look> {
    runs.into_iter()
        .filter_map(|mut run| {
            run.from = run.from.checked_sub(origin as u64)?;
            run.to = run.to.checked_sub(origin as u64)?;
            Some(run)
        })
        .collect()
}

#[cfg(test)]
mod timing_tests {
    use super::{FrameTiming, Timed, timing_added};

    #[test]
    fn nested_service_timings_accumulate_and_fail_closed() {
        let timing = timing_added(
            Some(FrameTiming::default()),
            Timed::Looks,
            Some([100, 20]),
            Some([130, 25]),
        )
        .unwrap();
        let timing = timing_added(
            Some(timing),
            Timed::Looks,
            Some([150, 30]),
            Some([190, 40]),
        )
        .unwrap();
        assert_eq!(timing.looks, [70, 15]);
        assert_eq!(timing.tokens, [0, 0]);
        assert!(
            timing_added(
                Some(timing),
                Timed::Tokens,
                Some([200, 50]),
                Some([199, 51])
            )
            .is_none()
        );
        assert!(
            timing_added(Some(timing), Timed::Tokens, Some([200, 50]), None)
                .is_none()
        );
        assert!(
            timing_added(None, Timed::Tokens, Some([200, 50]), Some([210, 51]))
                .is_none()
        );
    }
}
