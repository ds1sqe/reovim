#![no_std]
#![forbid(unsafe_code)]
//! The tui: Client-owned window geometry and presentation over `/self/dev`.
//!
//! It knows no Plugin or table. A key writes `/self/dev/input/keyboard`;
//! the window manager selects the focused view and owns the split tree.
//! The tui binds each window's allocated Size and row provider before
//! reading its View, then composes the panes and shared chrome. Exit
//! status comes from `/self/dev/exit`.
//!
//! What it does with the View is the whole of its work: the View names
//! the rd it is in the bytes of, and the tui keeps its own copy of
//! those bytes, watches them, and lays the View's cursor and spans out
//! over them in screen cells. It sees neither a link nor a terminal.

extern crate alloc;

mod chrome;
mod composition;
mod failures;
mod floating;
mod folds;
mod geometry;
mod kinetic;
mod layout;
mod paging;
mod panes;
mod pointer;
mod presentation;
mod retained;
mod rows;
mod scrollbar;
mod signs;
mod tabline;
mod theme;
mod view_options;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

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
    pointer: Handle,
    windows: Handle,
    scrolling: Handle,
    exit: Handle,
    display: Handle,
    /// `display/0/info/rows` and `.../cols`: the terminal's own size,
    /// written whenever it changes, beside the region's `size`.
    rows: Handle,
    cols: Handle,
}

impl Cells {
    /// Each of them opened once, with the right the tui needs of it.
    fn of(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let mut held = Vec::new();
        let mut open = |path, rights| -> Result<Handle, Error> {
            let rd = cell::resolve(ctx, dev, path)?;
            let h = ctx.open(rd, rights)?;
            held.push(h);
            Ok(h)
        };
        let result = (|| {
            Ok(Self {
                keyboard: open("input/keyboard", Rights::WRITE)?,
                pointer: open("input/pointer", Rights::WRITE)?,
                windows: open("windows", Rights::READ.union(Rights::WRITE))?,
                scrolling: open("scrolling", Rights::READ)?,
                exit: open("exit", Rights::READ)?,
                display: open("display/0/text", Rights::WRITE)?,
                rows: open("display/0/info/rows", Rights::WRITE)?,
                cols: open("display/0/info/cols", Rights::WRITE)?,
            })
        })();
        if result.is_err() {
            ops::shut(ctx, &held);
        }
        result
    }
}

struct PaneCells {
    watch: Handle,
    size: Handle,
    ask: Handle,
    view: Handle,
}

struct Pane {
    window: Rd,
    cells: PaneCells,
    shown: Option<window::View>,
    bytes: Vec<u8>,
    ask: open::Ask,
    name: String,
    named: Option<Rd>,
    options: view_options::Options,
    view_failed: bool,
    last_tile: Option<Rc<Frame>>,
    last_float: Option<Rc<floating::Layer>>,
    layout: Rc<layout::Layout>,
    size: (u16, u16),
    panel: Option<(
        reovim_client_api::windows::geometry::Rect,
        Rc<floating::Layer>,
    )>,
    presentation: core::cell::RefCell<Option<retained::Snapshot>>,
}

/// The rd a View named, laid out here: the handle the tui reads and
/// watches it through, what that rd is over once it is over anything,
/// its bytes as the tui last read them, where its history stands, and
/// the `looks` Driver of every Plugin that decorates it.
struct Laid {
    rd: Rd,
    h: Handle,
    source: Option<(Rd, Handle)>,
    text: Rc<String>,
    generation: Option<u64>,
    tracked: bool,
    utf8: bool,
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
    pane: Pane,
    panes: BTreeMap<Rd, Pane>,
    laid: Option<Laid>,
    cached: BTreeMap<Rd, Laid>,
    dirty: BTreeSet<Rd>,
    /// The size `frame` was last asked for.
    size: (u16, u16),
    main_rows: u16,
    chrome: chrome::Chrome,
    theme: theme::Theme,
    geometry: Rc<geometry::Geometry>,
    layouts: Rc<layout::Layouts>,
    pointing: pointer::Pointer,
    kinetic: kinetic::Kinetic,
    /// The size `display/0/info` was last told, `None` until it has
    /// been: the display's own facts, told on the first frame and
    /// whenever the terminal's size moves, not on `self.size`, which
    /// is the region's and starts already at what it assumes.
    told: Option<(u16, u16)>,
    /// The View, the text or the revisions moved since the last step.
    moved: bool,
    expiring: bool,
    syntax_pending: Cell<bool>,
    last_screen: RefCell<Option<display::Screen>>,
    failures: failures::Failures,
    timing_clock: Option<fn() -> Option<[u64; 2]>>,
    timing: Cell<Option<FrameTiming>>,
    timing_looks: Option<Rd>,
    /// Where this Client stands in the one stream of events, which the
    /// Host numbers for both sides.
    cursor: u64,
    revision: u64,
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
        Self::open_observed(host, dev, None)
    }

    /// Open with bounded, non-I/O startup observations; see [`Self::open`].
    ///
    /// The callback receives phase enter/leave and must not call this TUI.
    ///
    /// ```no_run
    /// # fn open(host: std::rc::Rc<reovim_client::Host>,
    /// # dev: reovim_kernel_interface::Rd) {
    /// let tui = reovim_client_tui::Tui::open_observed(
    ///     host, dev, Some(|_phase, _enter| {}),
    /// ).unwrap();
    /// # }
    /// ```
    ///
    /// # Errors
    /// As [`Self::open`].
    pub fn open_observed(
        host: Rc<Host>,
        dev: Rd,
        observer: Option<fn(&str, bool)>,
    ) -> Result<Self, Error> {
        let (layouts, geometry) =
            startup_observed(observer, "tui.layout", || {
                let layouts = layout::Layouts::install(&host)?;
                let geometry =
                    geometry::Geometry::install(&host, dev, layouts.clone())?;
                Ok::<_, Error>((layouts, geometry))
            })?;
        let focused = geometry.focused(&host.own())?.window;
        let cells = startup_observed(observer, "tui.cells", || {
            Cells::of(&host.own(), dev)
        })?;
        let chrome = startup_observed(observer, "tui.chrome", || {
            chrome::Chrome::open(&host.own(), dev)
        })?;
        let pane = startup_observed(observer, "tui.options", || {
            Pane::open(&host, focused, &layouts, !chrome.is_float(focused))
        })?;
        let theme = startup_observed(observer, "tui.theme", || {
            theme::Theme::open(&host.own(), dev)
        })?;
        // A Plugin's home coming under `/self` is a `looks` Driver a
        // later frame reads, so the tui watches its own root for as
        // long as it runs and never closes that watch.
        let _watching = ops::watch(&host.own(), SELF)?;
        let mut tui = Self {
            host,
            cells,
            pane,
            panes: BTreeMap::new(),
            laid: None,
            cached: BTreeMap::new(),
            dirty: BTreeSet::new(),
            size: FIRST,
            main_rows: FIRST.1 - 1,
            chrome,
            theme,
            geometry,
            layouts,
            pointing: pointer::Pointer::default(),
            kinetic: kinetic::Kinetic::default(),
            told: None,
            moved: false,
            expiring: false,
            syntax_pending: Cell::new(false),
            last_screen: RefCell::new(None),
            failures: failures::Failures::default(),
            timing_clock: None,
            timing: Cell::new(None),
            timing_looks: None,
            cursor: 0,
            revision: 0,
        };
        startup_observed(observer, "tui.first_view", || tui.stepped())?;
        // What the Plugin's own opening left on the watched rds is
        // already in the text read with them.
        let events = tui.since();
        tui.service("read events", events);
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
        self.expiring = false;
        self.local_presentation(false);
        self.kinetic.clear();
        let code = key.code().to_le_bytes().to_vec();
        if self.failures.row.is_some() && self.failures.active.is_empty() {
            self.failures.row = None;
            self.moved = true;
        }
        let result = ops::write(&self.ctx(), self.cells.keyboard, 0, code);
        self.service("keyboard input", result);
        self.stepped()
    }

    /// One step with nothing typed: what happened, and the frame.
    ///
    /// # Errors
    /// `Gone` when the connection to the Server could not be restored.
    pub fn tick(&mut self) -> Result<Step, Error> {
        self.expiring = false;
        self.local_presentation(false);
        let expiry = self.expired();
        if self.service("expire presentation", expiry).unwrap_or(false) {
            return Ok(Step::Changed);
        }
        let scroll = self.kinetic_tick();
        self.service("advance scrolling", scroll);
        let step = self.stepped()?;
        self.kinetic.settled(matches!(step, Step::Same));
        Ok(step)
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
        let wait = self.chrome.wait_ms(&self.ctx(), maximum)?;
        let wait = self.kinetic_wait(wait)?;
        self.presentation_wait(wait)
    }

    /// What to draw for `cols` by `rows`: the View laid out over the
    /// tui's own copy of the text it names. A size the region has not
    /// been written reaches it first, so the Plugin can move the View.
    ///
    /// # Errors
    /// What the Client says.
    pub fn frame(&mut self, cols: u16, rows: u16) -> Result<Frame, Error> {
        let frame = self
            .prepare_frame(cols, rows)
            .and_then(|()| self.frame_now(cols, rows))
            .or_else(|error| self.fold_pending_frame(error, cols, rows));
        let mut frame = self
            .service("draw frame", frame)
            .unwrap_or_else(|| self.previous_frame(cols, rows));
        self.show_failure(&mut frame, cols, rows);
        let published = self.drew(&frame, rows);
        if self.service("publish display", published).is_none() {
            self.show_failure(&mut frame, cols, rows);
        }
        if self.host.wire().server_lost() {
            return Err(Error::Gone);
        }
        Ok(frame)
    }

    fn prepare_frame(&mut self, cols: u16, rows: u16) -> Result<(), Error> {
        self.timing.set(self.timing_clock.map(|_| FrameTiming::default()));
        if !self.expiring {
            self.syntax_pending.set(false);
        }
        let changed =
            self.geometry.focused(&self.ctx())?.revision != self.revision;
        if self.expiring && ((cols, rows) != self.size || changed) {
            self.expiring = false;
            self.local_presentation(false);
        }
        if changed {
            self.stepped()?;
        }
        let height = self.chrome.height(rows);
        self.geometry.size(cols, height, rows);
        let host = self.host.clone();
        self.chrome.size(&host.own(), cols, rows)?;
        let resized = (cols, rows) != self.size;
        let current = self.geometry.focused(&self.ctx())?;
        let refocused = if self.size.0 >= 60 && cols < 60 {
            let result = self.close_unfocused_sides();
            self.service("resize side windows", result);
            false
        } else {
            self.focus_modal(&current)?
        };
        if resized
            || height != self.main_rows
            || current.revision != self.revision
            || refocused
        {
            self.size = (cols, rows);
            self.main_rows = height;
            self.size_panes()?;
            self.stepped()?;
        }
        if self.told != Some((cols, rows)) {
            // The display's own facts: the whole terminal, not the
            // region's, told on this frame, the first, or a resize.
            let line = |n: u16| format!("{n}\n").into_bytes();
            ops::write(&self.ctx(), self.cells.rows, 0, line(rows))?;
            ops::write(&self.ctx(), self.cells.cols, 0, line(cols))?;
            self.told = Some((cols, rows));
        }
        Ok(())
    }

    fn frame_now(&mut self, cols: u16, rows: u16) -> Result<Frame, Error> {
        let (mut frame, mut targets, edges) =
            self.compose_panes(cols, self.main_rows)?;
        if self.chrome.top(rows) > 0 {
            let line = self.chrome.top_line(cols, &self.theme.values);
            frame.lines.insert(0, line.text);
            frame.runs.insert(0, line.runs);
            frame.cursor.0 += 1;
        }
        self.compose_chrome_and_floats(&mut frame, cols, rows, &mut targets)?;
        self.pointer_areas(targets, edges);
        let scrolled = self.kinetic_drawn();
        self.service("acknowledge scrolling", scrolled);
        self.expiring = false;
        self.local_presentation(false);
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
        self.last_screen.replace(Some(screen));
        Ok(())
    }

    /// One step: the region's view read, which is the frame of the
    /// Plugin holding it, then what that left on the watched rds, then
    /// the rd the View names laid out.
    fn stepped(&mut self) -> Result<Step, Error> {
        let step = self.update_frame();
        if self.host.wire().server_lost() {
            return Err(Error::Gone);
        }
        Ok(match step {
            Some(Step::Quit(code)) => Step::Quit(code),
            _ if core::mem::take(&mut self.moved) => Step::Changed,
            other => other.unwrap_or(Step::Same),
        })
    }

    fn update_frame(&mut self) -> Option<Step> {
        // Drain before any Plugin reads its subscriptions in this frame.
        let drain = ops::since(&self.ctx(), self.cursor);
        let (events, _) = self.service("read events", drain)?;
        self.mark_cached(&events);
        let wire = self.host.wire().link().messages;
        let focus = self.focused_view();
        self.service("focus window", focus)?;
        let retired = self.retire_panes();
        self.service("retire windows", retired);
        let remote = self
            .pane
            .shown
            .as_ref()
            .is_some_and(|view| view.over.0 < LOCAL_BASE);
        // Remote mutations notify through the wire; local drafts announce
        // their changes locally without a second drain.
        if remote && self.host.wire().link().messages != wire {
            let drain = ops::since(&self.ctx(), self.cursor);
            self.service("read remote events", drain)?;
        }
        let exit = ops::read(&self.ctx(), self.cells.exit, 0, CHUNK);
        let held = self.service("read exit status", exit)?;
        if !held.is_empty() {
            let text = core::str::from_utf8(&held).unwrap_or("0");
            self.finish_failures();
            return Some(Step::Quit(text.trim().parse().unwrap_or(0)));
        }
        let mut events = self.after();
        let host = self.host.clone();
        let chrome = self.chrome.update(&host.own(), &events);
        self.moved |= self.service("refresh chrome", chrome).unwrap_or(false);
        let passive = self.passive_views();
        self.service("refresh passive windows", passive)?;
        events.extend(self.after());
        let settled = self.settled();
        self.outcome("settle window", self.pane.window, settled);
        // A passive pane may already have laid out the focused pane's draft.
        // Refresh its name only after reading the focused pane's own ask.
        if !events.is_empty() {
            let refresh = self.refresh();
            self.outcome("refresh history", self.pane.window, refresh);
        }
        let pruned = self.prune_text();
        self.service("release draft subscriptions", pruned);
        let options = self.pane.options.update(&host.own(), &events);
        self.moved |= self
            .outcome("read window options", self.pane.window, options)
            .unwrap_or(false);
        let options = self.update_options(&events);
        self.service("refresh window options", options);
        let theme = self.theme.update(&host.own(), &events);
        self.moved |= self.service("refresh theme", theme).unwrap_or(false);
        let current = self.geometry.focused(&self.ctx());
        self.revision = self.service("read focused window", current)?.revision;
        Some(if self.syntax_pending.get() { Step::Changed } else { Step::Same })
    }

    /// The view read whole, which is one frame of the Plugin holding
    /// the region. A region no Plugin holds reads empty and what was
    /// drawn stands.
    fn viewed(&mut self) -> Result<(), Error> {
        let bytes = ops::whole(&self.ctx(), self.pane.cells.view)?;
        if bytes.is_empty() || bytes == self.pane.bytes {
            return Ok(());
        }
        self.pane.shown = Some(decode(&bytes)?);
        self.pane.bytes = bytes;
        self.moved = true;
        Ok(())
    }

    /// The events drained: the laid text read again on a Modify or an
    /// Overflow, and its looks providers refreshed as they change.
    fn after(&mut self) -> Vec<Event> {
        let (events, cursor) = self.host.events(self.cursor);
        self.cursor = cursor;
        if events.is_empty() {
            return events;
        }
        self.mark_cached(&events);
        self.moved |= self.folds_changed(&events);
        // A new View owns the next layout. Events from its departed
        // draft must not refresh or retire the replacement.
        let replaced = self.pane.shown.as_ref().is_some_and(|view| {
            view.over != NONE && self.over() != Some(view.over)
        });
        if replaced {
            return events;
        }
        let over = self.over().unwrap_or(NONE);
        let read = self.reread(&events);
        self.outcome("refresh draft", over, read);
        let looks = self.relook(&events);
        self.outcome("refresh decorations", over, looks);
        if let Some(laid) = &self.laid {
            self.moved |= events
                .iter()
                .any(|event| laid.looks.iter().any(|&(rd, _)| rd == event.rd));
        }
        events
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
        let bytes = ops::read(&self.ctx(), self.pane.cells.ask, 0, CHUNK)?;
        let ask: open::Ask = decode(&bytes)?;
        let changed = ask != self.pane.ask;
        self.pane.ask = ask;
        // Retired child sources cannot supply the replacement's name.
        self.lay()?;
        if changed {
            self.pane.name = self.named()?;
        }
        Ok(())
    }

    /// The tui's own copy of the laid text, read again when the events
    /// say it moved: a Modify on it or on what it is over, or a ring
    /// that overflowed past the tui. A retired draft is reported.
    fn reread(&mut self, events: &[Event]) -> Result<(), Error> {
        let Some(laid) = &self.laid else { return Ok(()) };
        let rd = laid.rd;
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
        self.dirty.remove(&rd);
        self.read_text()
    }

    fn read_text(&mut self) -> Result<(), Error> {
        if self.laid.as_ref().is_some_and(|laid| laid.paging.is_some()) {
            return self.page_refresh();
        }
        let Some((rd, h, tracked)) =
            self.laid.as_ref().map(|laid| (laid.rd, laid.h, laid.tracked))
        else {
            return Ok(());
        };
        let generation = content_generation(&self.ctx(), h, tracked)?;
        let bytes = ops::whole(&self.ctx(), h)?;
        let after = content_generation(&self.ctx(), h, tracked)?;
        let generation = (generation == after).then_some(generation).flatten();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if tracked && generation.is_none() {
            self.dirty.insert(rd);
            self.moved = true;
        }
        if let Some(laid) = &mut self.laid {
            self.moved |= text != *laid.text;
            laid.line_count = view_options::line_count(&text);
            laid.text = Rc::new(text);
            laid.generation = generation;
            laid.utf8 = core::str::from_utf8(&bytes).is_ok();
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
        self.refresh_looks(rd)
    }

    fn refresh_looks(&mut self, rd: Rd) -> Result<(), Error> {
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
        let named = self.pane.shown.as_ref().map(|view| view.over);
        let Some(rd) = named else { return Ok(()) };
        if rd == NONE {
            return Ok(());
        }
        if self.over() == Some(rd) {
            self.refresh_dirty(rd)?;
            return self.page_refresh();
        }
        let laid = match self.cached.remove(&rd) {
            Some(laid) => laid,
            None => lay_on(
                &self.ctx(),
                rd,
                self.pane.shown.as_ref().ok_or(Error::Invalid)?,
                usize::from(self.main_rows),
            )?,
        };
        if let Some(before) = self.laid.replace(laid) {
            self.park_text(before)?;
        }
        if self
            .laid
            .as_ref()
            .is_some_and(|laid| laid.tracked && laid.generation.is_none())
        {
            self.dirty.insert(rd);
        }
        self.refresh_dirty(rd)?;
        self.page_refresh()?;
        // Selecting a cached Buffer is not a presentation change.
        // The name first: it is what takes the source, which the
        // revisions after it then see.
        if self.pane.named != Some(rd) {
            self.pane.name = self.named()?;
            self.pane.named = Some(rd);
        }
        if self.expiring { Ok(()) } else { self.refresh() }
    }

    fn refresh_dirty(&mut self, rd: Rd) -> Result<(), Error> {
        if self.dirty.remove(&rd) {
            self.read_text()?;
            self.refresh_looks(rd)?;
        }
        Ok(())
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
            self.pane.name = self.named()?;
        }
        Ok(())
    }

    /// What the region goes by: the name of what the laid rd is over,
    /// else the name of the rd the region was opened on, else the name
    /// it was opened with, else `[No Name]`.
    fn named(&mut self) -> Result<String, Error> {
        if let Some(source) = self.source()? {
            return Ok(ops::info(&self.ctx(), source)?
                .name
                .unwrap_or_else(|| self.pane.ask.name.clone()));
        }
        if self.pane.ask.target != NONE
            && !ops::info(&self.ctx(), self.pane.ask.target)?
                .apis
                .contains(&reovim_client_api::draft::hash())
        {
            return name_of(&self.ctx(), self.pane.ask.target);
        }
        let opened = (!self.pane.ask.name.is_empty())
            .then(|| own_name(&self.pane.ask.name));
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
        let Some(view) = &self.pane.shown else { return Ok(()) };
        let host = self.host.clone();
        let own = host.own();
        let mut ctx: &dyn Calls = &own;
        let height = usize::from(self.main_rows).max(1);
        let shape = pages::Call(&mut ctx, laid.h).snapshot()?;
        if !paging::needed(held, &shape, view, height) {
            return Ok(());
        }
        let changed = shape.generation != held.generation
            || shape.rows != held.total as u64
            || u64::from(shape.stride) != held.stride as u64;
        let (page, text) = paging::read(ctx, laid.h, view, height)?;
        if let Some(laid) = &mut self.laid {
            laid.line_count = page.total.max(1);
            laid.text = Rc::new(text);
            laid.generation = laid.tracked.then_some(page.generation);
            laid.utf8 = true;
            laid.paging = Some(page);
        }
        // View/focus changes already announce viewport movement.
        self.moved |= changed;
        Ok(())
    }

    fn text(&self) -> &str {
        self.laid.as_ref().map_or("", |laid| laid.text.as_str())
    }

    /// Ask the Client cache only after the visible text has been refreshed.
    /// Captures live for this frame; generation checks belong to the cache.
    fn tokens(
        &self,
        bytes: &[(usize, usize)],
    ) -> (Vec<(u64, display::Run)>, bool) {
        if !self.pane.options.values.syntax {
            return (Vec::new(), true);
        }
        let Some(laid) = &self.laid else { return (Vec::new(), false) };
        if bytes.is_empty() {
            return (Vec::new(), false);
        }
        let ctx = self.ctx();
        let Ok(rd) = ops::lookup(&ctx, laid.rd, "tokens") else {
            return (Vec::new(), false);
        };
        let Ok(h) = ctx.open(rd, Rights::READ) else {
            return (Vec::new(), false);
        };
        let (from, to) = token_range(self.text(), bytes);
        let range = syntax::Range {
            from: as64(from + self.origin()),
            to: as64(to + self.origin()),
        };
        let mut calls: &dyn Calls = &ctx;
        let answer = syntax::Call(&mut calls, h).tokens(range);
        let _ = ops::close(&ctx, h);
        let Ok(tokens) = answer else { return (Vec::new(), false) };
        self.syntax_pending.set(self.syntax_pending.get() || !tokens.settled);
        let runs = tokens
            .items
            .iter()
            .filter_map(|capture| token(capture, &self.theme.values))
            .filter_map(|(priority, mut run)| {
                run.from = run.from.checked_sub(self.origin() as u64)?;
                run.to = run.to.checked_sub(self.origin() as u64)?;
                Some((priority, run))
            })
            .collect();
        (runs, tokens.settled)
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
            window: self.pane.window,
            from: as64(first.0 + self.origin()),
            to: as64(last.1 + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            let answer = self.timed_looks(rd, || self.runs(h, range.clone()));
            match answer {
                Ok(runs) => found.extend(local_looks(runs, self.origin())),
                Err(error) => grumbled(&self.ctx(), rd, error),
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
            window: self.pane.window,
            from: as64(first.0 + self.origin()),
            to: as64(to + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            let answer = self.virtuals(rd, h, range.clone());
            self.pending_lines(&answer);
            match answer {
                Ok(lines) => self.valid_lines(rd, &range, lines, &mut found),
                Err(Error::Unsupported) => (),
                Err(error) => grumbled(&self.ctx(), rd, error),
            }
        }
        found.sort_by_key(|line| (line.at, line.placement, line.priority));
        found
    }

    fn pending_lines(&self, answer: &Result<Vec<looks::Virtual>, Error>) {
        if matches!(answer, Err(Error::Busy | Error::Stale)) {
            self.syntax_pending.set(true);
        }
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
        let origin = self.origin() as u64;
        let invalid = lines.iter().any(|line| line.at < origin);
        let lines: Vec<_> = lines
            .into_iter()
            .filter_map(|mut line| {
                line.at = line.at.checked_sub(origin)?;
                Some(line)
            })
            .collect();
        let local = looks::Range {
            window: range.window,
            from: range.from.saturating_sub(origin),
            to: range.to.saturating_sub(origin),
        };
        let valid =
            |line: &looks::Virtual| valid_virtual(self.text(), &local, line);
        let invalid = invalid || lines.iter().any(|line| !valid(line));
        found.extend(lines.into_iter().filter(valid));
        if invalid {
            grumbled(&self.ctx(), rd, Error::Invalid);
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
        format!(
            "{}  {line}:{}  {revision}   {word}",
            self.pane.name,
            column + 1
        )
    }
}

/// Whole logical lines cover clipped/wrapped facts and their final LF.
fn token_range(text: &str, bytes: &[(usize, usize)]) -> (usize, usize) {
    let (Some(first), Some(last)) = (bytes.first(), bytes.last()) else {
        return (0, 0);
    };
    let from = text[..first.0].rfind('\n').map_or(0, |at| at + 1);
    let end = last.1;
    if end > last.0 && text.as_bytes().get(end - 1) == Some(&b'\n') {
        return (from, end);
    }
    let to = text[end..].find('\n').map_or(text.len(), |at| end + at + 1);
    (from, to)
}

fn grumbled(ctx: &dyn Calls, rd: Rd, error: Error) {
    let said = format!("<7>looks rd={} {error:?}", rd.0);
    let Ok(log) = cell::resolve(ctx, ROOT, "/sys/log") else { return };
    let _ = ops::put(ctx, log, said.into_bytes());
}

fn valid_virtual(
    text: &str,
    range: &looks::Range,
    line: &looks::Virtual,
) -> bool {
    let at = at_of(line.at);
    line.placement <= looks::Virtual::OVERLAY
        && valid_column(text, line)
        && (range.from..=range.to).contains(&line.at)
        && text.is_char_boundary(at)
        && !line.text.chars().any(|c| c.is_control() && c != '\t')
}

fn valid_column(text: &str, item: &looks::Virtual) -> bool {
    if item.placement != looks::Virtual::OVERLAY {
        return item.column == 0;
    }
    let at = at_of(item.at);
    (at == 0 || text.as_bytes().get(at.wrapping_sub(1)) == Some(&b'\n'))
        && item.text.chars().all(|c| !c.is_control() && width(c) == 1)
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
    let history = apis.contains(&history::hash());
    let h = ops::watch(ctx, rd)?;
    let tracked = apis.contains(&reovim_client_api::draft::hash());
    let result = (|| {
        let generation = content_generation(ctx, h, tracked)?;
        let (paging, text, utf8) = if apis.contains(&pages::hash()) {
            let (paging, text) = paging::read(ctx, h, view, height.max(1))?;
            (Some(paging), text, true)
        } else {
            let bytes = ops::whole(ctx, h)?;
            let utf8 = core::str::from_utf8(&bytes).is_ok();
            (None, String::from_utf8_lossy(&bytes).into_owned(), utf8)
        };
        let after = content_generation(ctx, h, tracked)?;
        let generation = (generation == after).then_some(generation).flatten();
        Ok(Laid {
            rd,
            h,
            source: None,
            line_count: paging.as_ref().map_or_else(
                || view_options::line_count(&text),
                |page| page.total.max(1),
            ),
            text: Rc::new(text),
            paging,
            generation,
            tracked,
            utf8,
            head: 0,
            published: 0,
            history,
            looks: looks_of(ctx, rd)?,
        })
    })();
    if result.is_err() {
        ops::close(ctx, h)?;
    }
    result
}

fn content_generation(
    mut ctx: &dyn Calls,
    h: Handle,
    tracked: bool,
) -> Result<Option<u64>, Error> {
    tracked
        .then(|| reovim_client_api::draft::Call(&mut ctx, h).generation())
        .transpose()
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
    if let Some((source, watched)) = laid.source {
        close_retired(ctx, watched, source)?;
    }
    close_retired(ctx, laid.h, laid.rd)
}

fn close_retired(ctx: &dyn Calls, handle: Handle, rd: Rd) -> Result<(), Error> {
    let result = ops::close(ctx, handle);
    if matches!(result, Err(Error::Invalid | Error::Gone | Error::Closed))
        && matches!(
            ops::info(ctx, rd),
            Err(Error::Invalid | Error::Gone | Error::Closed)
        )
    {
        return Ok(());
    }
    result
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
        let next = next_cell(cell, c, 8);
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
const fn next_cell(cell: usize, c: char, tabstop: usize) -> usize {
    if c == '\t' { cell / tabstop * tabstop + tabstop } else { cell + width(c) }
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
    fn token_ranges_cover_blank_wrapped_and_newline_terminated_rows() {
        let text = "\none two\nlast";
        assert_eq!(super::token_range(text, &[(0, 0)]), (0, 1));
        assert_eq!(super::token_range(text, &[(3, 5)]), (1, 9));
        assert_eq!(super::token_range(text, &[(1, 9)]), (1, 9));
        assert_eq!(super::token_range(text, &[(10, 11)]), (9, 13));
        assert_eq!(super::token_range("", &[(0, 0)]), (0, 0));
    }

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
