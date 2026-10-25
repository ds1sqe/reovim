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
use reovim_text_api::history;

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
/// `rows - 1` text rows as the terminal shows them (a tab already the
/// spaces to its stop, a wide char two cells), the cursor as (row,
/// cell) on them, `runs` a line the same shape `display::Line`'s own
/// are (already resolved to a look and to the bytes of that line), and
/// the status row.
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
        let cells = Cells::of(&host.own(), dev)?;
        let chrome = chrome::Chrome::open(&host.own(), dev)?;
        let options = view_options::Options::open(&host.own(), dev)?;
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
        let mut frame = self.laid_out(cols, height.saturating_add(1));
        if rows == 1 {
            frame.status.clear();
        }
        if self.chrome.top(rows) > 0 {
            frame.lines.insert(0, self.chrome.line("bufferline", cols));
            frame.runs.insert(0, Vec::new());
            frame.cursor.0 += 1;
        }
        self.chrome.compose(&mut frame, cols, rows);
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
        if ask != self.ask {
            self.ask = ask;
            self.name = self.named()?;
        }
        self.lay()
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
        let laid = lay_on(&self.ctx(), rd)?;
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
    fn text(&self) -> &str {
        self.laid.as_ref().map_or("", |laid| laid.text.as_str())
    }

    /// The View in cells: the lines from its top, the spans and the
    /// cursor on them, and the status row.
    fn laid_out(&self, cols: u16, rows: u16) -> Frame {
        self.syntax_pending.set(false);
        let columns = usize::from(cols.max(1));
        let count = self.laid.as_ref().map_or(1, |laid| laid.line_count);
        let gutter = self.options.width(count, columns);
        let width = columns - gutter;
        let height = usize::from(rows.saturating_sub(1).max(1));
        let text = self.text();
        let Some(view) = self.shown.as_ref() else {
            return Frame {
                status: self.status_row(cols, 0, ""),
                ..Frame::default()
            };
        };
        let cursor = boundary(text, at_of(view.cursor));
        let mut frame = Frame {
            status: self.status_row(cols, cursor, &view.status),
            shape: view.shape,
            ..Frame::default()
        };
        let at = start_of(text, boundary(text, at_of(view.top)));
        let mut bytes = source_rows(text, at, height);
        let mut virtuals = self.lines(&bytes);
        let first = visible_top(&bytes, &virtuals, cursor, height);
        if first > 0 {
            bytes = source_rows(text, bytes[first].0, height);
            virtuals = self.lines(&bytes);
        }
        let mut served = self.timed(Timed::Tokens, || self.tokens(&bytes));
        served.extend(self.looks(&bytes).into_iter().map(|span| {
            display::Run {
                from: span.from,
                to: span.to,
                style: sgr::look(span.style),
            }
        }));
        let mut next = 0;
        let current =
            if gutter > 0 { view_options::line_at(text, cursor) } else { 0 };
        let first = bytes.first().map_or(0, |&(at, _)| at);
        let line =
            if gutter > 0 { view_options::line_at(text, first) } else { 0 };
        while next < bytes.len() && frame.lines.len() < height {
            let on = bytes[next];
            next += 1;
            let row = cell(frame.lines.len());
            frame.lines.push(shown(&text[on.0..on.1], width));
            self.on_row(&mut frame, view, row, on, (cursor, width), &served);
            view_options::numbered(
                &mut frame,
                usize::from(row),
                (line + next - 1, current, gutter),
                &self.options,
            );
            let before = frame.lines.len();
            virtual_rows(&mut frame, anchored(&virtuals, on), width, height);
            view_options::empty_gutters(&mut frame, before, gutter);
        }
        frame
    }

    /// Ask the Client cache only after the visible text has been refreshed.
    /// Captures live for this frame; generation checks belong to the cache.
    fn tokens(&self, bytes: &[(usize, usize)]) -> Vec<display::Run> {
        let Some(laid) = &self.laid else { return Vec::new() };
        let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
            return Vec::new();
        };
        let ctx = self.ctx();
        let Ok(rd) = ops::lookup(&ctx, laid.rd, "tokens") else {
            return Vec::new();
        };
        let Ok(h) = ctx.open(rd, Rights::READ) else { return Vec::new() };
        let range = syntax::Range { from: as64(first.0), to: as64(last.1) };
        let mut calls: &dyn Calls = &ctx;
        let answer = syntax::Call(&mut calls, h).tokens(range);
        let _ = ops::close(&ctx, h);
        let Ok(mut tokens) = answer else { return Vec::new() };
        self.syntax_pending.set(!tokens.settled);
        tokens.items.sort_by_key(|capture| capture.priority);
        tokens.items.iter().filter_map(token).collect()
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
        let range = looks::Range { from: as64(first.0), to: as64(last.1) };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            let answer = self.timed_looks(rd, || self.runs(h, range.clone()));
            match answer {
                Ok(runs) => found.extend(runs),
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
        let range = looks::Range { from: as64(first.0), to: as64(to) };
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
            let at = at_of(line.at);
            (range.from..=range.to).contains(&line.at)
                && self.text().is_char_boundary(at)
                && !line.text.chars().any(|c| c.is_control() && c != '\t')
        };
        let invalid = lines.iter().any(|line| !valid(line));
        found.extend(lines.into_iter().filter(valid).map(|mut line| {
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
        looks::Call(&mut ctx, h).runs(range)
    }

    /// One looks Driver's trouble, in the log at `debug`; the frame
    /// goes out without it and the next one asks it again.
    fn grumbled(&self, rd: Rd, error: Error) {
        let said = format!("<7>looks rd={} {error:?}", rd.0);
        let ctx = self.ctx();
        let Ok(log) = cell::resolve(&ctx, ROOT, "/sys/log") else { return };
        let _ = ops::put(&ctx, log, said.into_bytes());
    }

    /// What falls on the row `row`, the line of bytes `at..end`: the
    /// resolved looks `served` and then the View's own spans, meaning resolved
    /// to a look and cells to the bytes of `frame.lines[row]` (already
    /// pushed), and the cursor when it is there.
    ///
    /// The row the cursor is on draws every hidden cell of itself; the
    /// rest close up over theirs, so the row as it is drawn is what
    /// `frame.lines[row]` then holds.
    fn on_row(
        &self,
        frame: &mut Frame,
        view: &window::View,
        row: u16,
        (at, end): (usize, usize),
        (cursor, width): (usize, usize),
        served: &[display::Run],
    ) {
        let line = &self.text()[at..end];
        let cells = |(from, to, style): (u64, u64, u64)| {
            span_on(line, (at, end), (from, to))
                .map(|(from, to)| (style, cell(from), cell(to)))
        };
        let looks = served.iter().map(|it| (it.from, it.to, it.style));
        let own =
            view.spans.iter().map(|it| (it.from, it.to, sgr::look(it.style)));
        let spans: Vec<(u64, u16, u16)> =
            looks.chain(own).filter_map(cells).collect();
        let held = (at..=end).contains(&cursor);
        let row = usize::from(row);
        let (drawn, resolved) = rowed(&frame.lines[row], &spans, !held);
        frame.lines[row] = drawn;
        frame.runs.push(resolved);
        if held {
            // The row the cursor is on hides nothing, so its cells are
            // the line's own and the column is counted over them.
            let on = cell_at(line, cursor - at, view.shape);
            frame.cursor = (cell(row), cell(on.min(width - 1)));
        }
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
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        let (head, published) = self
            .laid
            .as_ref()
            .map_or((0, 0), |laid| (laid.head, laid.published));
        let mark = if head == published { "" } else { "[+]" };
        format!("{}  {line}:{}  r{head}{mark}   {word}", self.name, column + 1)
    }
}

fn source_rows(
    text: &str,
    mut at: usize,
    height: usize,
) -> Vec<(usize, usize)> {
    let last = text.len() - usize::from(text.ends_with('\n'));
    let mut bytes = Vec::new();
    while bytes.len() < height && at <= last {
        let end = end_of(text, at);
        bytes.push((at, end));
        at = end + 1;
    }
    bytes
}

fn virtual_rows(
    frame: &mut Frame,
    lines: &[looks::Virtual],
    width: usize,
    height: usize,
) {
    for line in lines.iter().take(height - frame.lines.len()) {
        virtual_row(frame, line, width);
    }
}

fn anchored(
    lines: &[looks::Virtual],
    (at, end): (usize, usize),
) -> &[looks::Virtual] {
    let first = lines.partition_point(|line| at_of(line.at) < at);
    let last = lines.partition_point(|line| at_of(line.at) <= end);
    &lines[first..last]
}

/// Drop source rows until output above the cursor fits beside it.
fn visible_top(
    bytes: &[(usize, usize)],
    lines: &[looks::Virtual],
    cursor: usize,
    height: usize,
) -> usize {
    let Some(on) =
        bytes.iter().position(|&(at, end)| (at..=end).contains(&cursor))
    else {
        return 0;
    };
    let costs: Vec<usize> = bytes[..on]
        .iter()
        .map(|&span| 1 + anchored(lines, span).len())
        .collect();
    let mut row: usize = costs.iter().sum();
    let mut first = 0;
    while row >= height {
        row -= costs[first];
        first += 1;
    }
    first
}

fn virtual_row(frame: &mut Frame, line: &looks::Virtual, width: usize) {
    let text = shown(&line.text, width);
    let style = sgr::look(line.style);
    let runs = if style == 0 || text.is_empty() {
        Vec::new()
    } else {
        vec![display::Run { from: 0, to: as64(text.len()), style }]
    };
    frame.lines.push(text);
    frame.runs.push(runs);
}

/// Theme metadata and unknown names never erase an overlapping capture.
fn token(capture: &syntax::Capture) -> Option<display::Run> {
    let style = sgr::capture(&capture.kind);
    let to = capture.at.checked_add(capture.len)?;
    (style != 0).then_some(display::Run { from: capture.at, to, style })
}

/// `rd` as the tui lays a View out over it: opened READ, watched, and
/// read whole.
fn lay_on(ctx: &dyn Calls, rd: Rd) -> Result<Laid, Error> {
    let history = ops::info(ctx, rd)?.apis.contains(&history::decl().hash());
    let h = ops::watch(ctx, rd)?;
    let text = String::from_utf8_lossy(&ops::whole(ctx, h)?).into_owned();
    let looks = looks_of(ctx, rd)?;
    Ok(Laid {
        rd,
        h,
        source: None,
        line_count: view_options::line_count(&text),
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

/// Where the line holding byte `at` starts.
fn start_of(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// The newline ending the line that starts at `at`, or the text's end.
fn end_of(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// The cells `line` takes up to byte `n`, a tab reaching its stop and
/// a wide char two cells.
fn cells_upto(line: &str, n: usize) -> usize {
    let mut cells = 0;
    for (at, c) in line.char_indices() {
        if at >= n {
            break;
        }
        cells = next_cell(cells, c);
    }
    cells
}

/// The cell the cursor is drawn at when it is on byte `at`: where that
/// char starts, but a block on a tab takes the tab's last cell, as
/// nvim draws it. A bar stands before the char, so it keeps the first.
fn cell_at(line: &str, at: usize, shape: u64) -> usize {
    let cells = cells_upto(line, at);
    match line[at.min(line.len())..].chars().next() {
        Some('\t') if shape != BAR => next_cell(cells, '\t') - 1,
        _ => cells,
    }
}

/// `span` on the line of bytes `at..end`, in cells, `to` exclusive;
/// `None` when it does not reach the line or holds no cell of it. A
/// span that takes the line's newline takes the cell past its end,
/// which is how a whole selected line shows.
fn span_on(
    line: &str,
    (at, end): (usize, usize),
    (from, to): (u64, u64),
) -> Option<(usize, usize)> {
    let (from, to) = (at_of(from), at_of(to));
    if from > end || to <= at {
        return None;
    }
    let cells = |byte: usize| cells_upto(line, byte.saturating_sub(at));
    let past = usize::from(to > end);
    let (from, to) = (cells(from), cells(to) + past);
    (from < to).then_some((from, to))
}

/// `spans` (resolved look, cell-from, cell-to) on one row, projected
/// to the bytes of `shown` — that row already truncated to its own
/// width, as the terminal draws it: the row as it is drawn, and its
/// runs in the bytes of that.
///
/// Paint order is syntax tokens, Plugin looks by rising priority, then
/// the View's own spans: painted here into one
/// look a cell, a later one over whatever an earlier one left, so a
/// span is whole wherever it stands and nothing needs a clip to say
/// so. A span the theme holds no look for paints nothing — it does not
/// erase what is already there. Set fields override lower fields; unset
/// fields show through. One cell past `shown`'s own is the
/// newline a run may take, which is how a whole selected line shows;
/// equal neighbours, that one included, then coalesce into runs.
///
/// `hide` leaves every cell whose look is hidden out of the row, which
/// closes up over it: it is on for every row but the one the cursor is
/// on.
fn rowed(
    shown: &str,
    spans: &[(u64, u16, u16)],
    hide: bool,
) -> (String, Vec<display::Run>) {
    let cells: usize = shown.chars().map(width).sum();
    let mut looks = vec![0u64; cells + 1];
    for &(style, from, to) in spans {
        let look = style;
        if look == 0 {
            continue;
        }
        let from = usize::from(from).min(looks.len());
        let to = usize::from(to).min(looks.len());
        for lower in &mut looks[from..to] {
            *lower = look::over(*lower, look);
        }
    }
    let (text, kept) = closed(shown, &looks, hide);
    let runs = coalesced(&text, &kept);
    (text, runs)
}

/// `shown` with every hidden cell left out where `hide` says so, and
/// the look of each cell that is left, the newline's own last.
///
/// The hidden bit is off every look here: it says what the drawer does
/// and never what a cell that is drawn looks like.
fn closed(shown: &str, looks: &[u64], hide: bool) -> (String, Vec<u64>) {
    let mut text = String::new();
    let mut kept: Vec<u64> = Vec::with_capacity(looks.len());
    let mut at = 0;
    for c in shown.chars() {
        let (held, wide) = (looks[at], width(c));
        at += wide;
        if hide && held & look::HIDDEN != 0 {
            continue;
        }
        text.push(c);
        kept.extend(core::iter::repeat_n(held & !look::HIDDEN, wide));
    }
    kept.push(looks[at] & !look::HIDDEN);
    (text, kept)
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
