//! `/self/dev`, the Client's own devices as cells.
//! `/self/env` offers the Client's named text values through the env api.
//!
//! One Module, two Drivers, one `RefCell` each. What a Client used to
//! answer in Rust is a tree here: where it stands, what was typed, how
//! big the region is, what is shown in it, and the code it leaves with.
//!
//! ```text
//! /self/dev/
//!   buffers          call: the Client's own Buffers, crate::buffers
//!   clipboard        read/write: the machine's clipboard, whole
//!   cwd              read: where the Client stands, text
//!   display/0/info/rows  read/write: the terminal's own rows, decimal
//!   display/0/info/cols  read/write: the terminal's own cols, decimal
//!   display/0/text   read/write: the Screen the Client last drew
//!   exit             read/write: the code in decimal; empty for none
//!   input/keyboard   read/write: the stream of presses
//!   input/pointer    read/write: Client-stamped pointer observations
//!   scrolling        call: the explicit kinetic setting, default off
//!   link             read: what the wire has carried, labelled text
//!   open             call: open(Ask), back()
//!   present          read: adapter timing and unsuccessful observations
//!   windows/0/ask    read: the Ask this region was opened with
//!   windows/0/size   read/write: the Size record
//!   windows/0/view   read: the view of the Plugin holding the region
//! ```
//!
//! The Plugin holding the region is a Module the Client loaded under
//! its own name at `/self`, and a read of `windows/0/view` is the read
//! of that Plugin's own `view`, forwarded. An `open` swaps them: the
//! ask is recorded where it is made and acted on at the head of the
//! next read of the view, which is after the Plugin that asked has
//! returned.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::rc::{Rc, Weak};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

mod chrome;
mod decoration;
mod floats;
mod input;
mod model;
mod palette;
mod pane;
mod pointer;
mod tabs;
mod windows;

use pane::{InputStart, Pane, Part as PanePart};

use reovim_client_api::chrome::{regions, rows, theme};
use reovim_client_api::{NONE, keyboard, open, part, window};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Kind,
    Module, Rd, Reply, Rights,
};
use reovim_sdk::env::{Store, env};
use reovim_sdk::{cell, decode, encode, ops};

use crate::buffers::Buffers;
use crate::client::ROOT;
use crate::host::{Host, SELF};

/// Presses the stream keeps: a burst nobody reads cannot grow it, and
/// no burst a person can type is lost.
const RING: usize = 1024;

/// The size the region is taken for until something writes one.
const FIRST: window::Size = window::Size { cols: 80, rows: 23 };

/// The bytes of one key code, which a write of the keyboard is a run
/// of.
const KEY: usize = 8;

/// The level an entry `dev` writes to `/sys/log` goes in at.
const WARN: &str = "<4>";

/// Where the fs Module mirrors the directory the Client runs over.
const MIRROR: &str = "/module/fs/root";

/// What a Client asks its table for.
///
/// A name is the one a Plugin gave `open`; a shape is what the rd to
/// be shown is, a Container or a cell, for an `open` that named no
/// Plugin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Want<'a> {
    Named(&'a str),
    Container,
    Cell,
}

/// How the region's Plugin is made, which is the app's to say: the name
/// it is loaded under at `/self`, the Module and its Drivers. A Want
/// the app has no Plugin for is `None`.
pub type Table = Box<dyn Fn(Want<'_>) -> Option<(String, Booted)>>;

/// What reads the machine's clipboard.
pub type Read = Box<dyn Fn() -> Result<Vec<u8>, Error>>;

/// What writes it.
pub type Write = Box<dyn Fn(&[u8]) -> Result<(), Error>>;

/// The clipboard of the machine the person sits at, as the pair of
/// closures the app injects.
///
/// The Client links no host crate, so the tool is reached this way and
/// its failures arrive as the Kernel's: no tool is `Unsupported`, a
/// tool that failed is `Busy`.
pub struct Clip {
    read: Read,
    write: Write,
    start: Option<crate::jobs::Start>,
}

impl Clip {
    /// One over `read` and `write`.
    #[must_use]
    pub const fn new(read: Read, write: Write) -> Self {
        Self { read, write, start: None }
    }

    /// Bind nonblocking clipboard work; see the job API for completion.
    /// The callback receives clipboard.read with empty input, or
    /// clipboard.write with owned bytes. It must start without waiting.
    ///
    /// ```
    /// let clip = reovim_client::Clip::background(alloc::boxed::Box::new(
    ///     |_, _| Err(reovim_client::Error::Unsupported),
    /// ));
    /// # extern crate alloc;
    /// ```
    #[must_use]
    pub fn background(start: crate::jobs::Start) -> Self {
        let mut clip = Self::none();
        clip.start = Some(start);
        clip
    }

    pub(crate) fn start(
        &self,
        write: bool,
        input: Vec<u8>,
    ) -> Result<Box<dyn crate::jobs::Work>, Error> {
        let name = if write { "clipboard.write" } else { "clipboard.read" };
        if let Some(start) = &self.start {
            return start(name, input);
        }
        let output = if write {
            (self.write)(&input)?;
            Vec::new()
        } else {
            (self.read)()?
        };
        Ok(Box::new(Immediate(Some(Ok(output)))))
    }

    /// A Client that was given no machine: both `Unsupported`, which
    /// is what a host with no tool on PATH answers.
    #[must_use]
    pub fn none() -> Self {
        Self::new(
            Box::new(|| Err(Error::Unsupported)),
            Box::new(|_| Err(Error::Unsupported)),
        )
    }
}

struct Immediate(Option<Result<Vec<u8>, Error>>);

impl crate::jobs::Work for Immediate {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.take()
    }
}

/// Which cell of `display/0` an rd is: `rows` and `cols` its own size
/// (the whole terminal, not the region's) and `text` the frame it
/// shows.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Part {
    Rows,
    Cols,
    Text,
}

impl Part {
    /// Where it stands in the display's own bytes, one slot each.
    const fn slot(self) -> usize {
        match self {
            Self::Rows => 0,
            Self::Cols => 1,
            Self::Text => 2,
        }
    }
}

/// Which cell of `dev` an rd is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Held {
    Clipboard,
    Clock,
    Cwd,
    Display(Part),
    Exit,
    Showtabline,
    Scrollbar,
    Keyboard,
    Pointer,
    Scrolling,
    Link,
    Present,
    Open,
    Env,
    Regions,
    Attached(Rd, chrome::Part),
    Theme,
    Preset(bool),
    /// `input`, `windows`, `display` and `display/0`, which hold the
    /// rest.
    Dir,
    Within(Rd, PanePart),
    Manager,
    TreeNode(Rd),
    Tab(Rd),
    Tabs,
}

/// One handle `dev` gave out: what it is on, and, for the keyboard, how
/// far down the stream it has read.
struct Slot {
    rd: Rd,
    at: u64,
    /// The region context's primary subscription; None for observers.
    primary_window: Option<Rd>,
    acknowledged: u64,
    /// For a cell made at the read, what this handle read at 0, which
    /// every read past it is served from; empty for the rest.
    snap: Vec<u8>,
    lease: bool,
}

/// The stream of presses, and how many have fallen off its front.
struct Stream {
    held: VecDeque<(u64, keyboard::Press)>,
    first: u64,
}

/// The Plugin holding the region: the name it is loaded under, and the
/// handle on the `view` it serves.
struct Region {
    name: String,
    view: Handle,
    rd: Rd,
    owner: Option<Rd>,
    over: Rd,
    keyboard: Option<u64>,
}

/// Everything `dev` holds.
struct State {
    home: Option<Rd>,
    cells: BTreeMap<Rd, Held>,
    handles: BTreeMap<u64, Slot>,
    next: u64,
    /// The rd of this Client at the server, which stamps a press.
    client: Rd,
    dir: String,
    /// `display/0`'s own bytes, one slot a [`Part`]: the frame the
    /// Client last drew and the two facts of its own size, decimal
    /// text; empty until the drawer has written that part, a display
    /// holding only the facts it has.
    display: [Vec<u8>; 3],
    exit: Option<u8>,
    showtabline: u8,
    scrollbar: bool,
    /// Present only while the arriving Module opens its devices at start.
    opening: Option<input::Opening>,
    keys: Stream,
    pointer: pointer::Stream,
    kinetic: bool,
    bars: BTreeMap<Rd, chrome::Bar>,
    retaining: Option<Rd>,
    focus: Option<Rd>,
    theme: theme::Theme,
    panes: BTreeMap<Rd, Pane>,
    model: model::Model,
}

impl State {
    fn pane(&self, window: Rd) -> Result<&Pane, Error> {
        self.panes.get(&window).ok_or(Error::Gone)
    }

    fn pane_mut(&mut self, window: Rd) -> Result<&mut Pane, Error> {
        self.panes.get_mut(&window).ok_or(Error::Gone)
    }

    fn pressed(&mut self, press: keyboard::Press) -> Result<(), Error> {
        let identity = self.keys.end();
        self.keys.push(press.clone());
        self.pane_mut(self.model.active.focused)?
            .keys
            .push_at(identity, press.clone());
        let Some(root) = self.focus else { return Ok(()) };
        self.bars.get_mut(&root).ok_or(Error::Gone)?.keys.push(press);
        Ok(())
    }

    /// `display/0`'s bytes of `part`.
    fn shown(&self, part: Part) -> Vec<u8> {
        self.display[part.slot()].clone()
    }

    /// `display/0`'s bytes of `part`, set whole.
    fn set(&mut self, part: Part, bytes: Vec<u8>) {
        self.display[part.slot()] = bytes;
    }
}

/// The Client's own Driver, and its Module.
pub struct Dev {
    env: Store,
    /// The Host that loaded it: a swap loads and unloads a Plugin
    /// there, which `Calls` cannot spell.
    host: Weak<Host>,
    table: Table,
    /// The second Driver, which holds the drafts and nothing else.
    buffers: Rc<Buffers>,
    jobs: Rc<crate::jobs::Jobs>,
    state: RefCell<State>,
}

/// `/self/dev` loaded at `host`, over the region `file` names: its rd.
///
/// `clip` is the machine's clipboard, [`Clip::none`] for a Client that
/// was given none. `dir` is where the Client stands, `file` a name
/// under the root or nothing, `line` the line to begin at, counted
/// from 1, and `locator` where in that file to land, in the grammar
/// the Plugin that serves it owns and nobody here reads (see
/// [`open::Ask`]); an empty one asks for nothing. The first Plugin
/// comes of the ask this leaves in `windows/0/ask`, at the first read
/// of the view.
///
/// # Errors
/// What `load` says, and `Invalid` if `dev` did not register.
pub fn boot(
    host: &Rc<Host>,
    table: Table,
    clip: Clip,
    dir: &str,
    file: Option<&str>,
    line: Option<u64>,
    locator: &str,
) -> Result<Rd, Error> {
    let dev = Rc::new(Dev::new(host, table, dir, file, line, locator));
    let drivers: Vec<Rc<dyn Driver>> =
        alloc::vec![dev.clone(), dev.buffers.clone(), dev.jobs.clone()];
    let module = host.load("dev", dev.clone(), drivers)?;
    host.jobs.bind_clipboard(clip);
    host.jobs.module(module);
    host.bind_drafts(Rc::downgrade(&dev.buffers), module);
    // A Client with no devices reads no key and draws no frame, so the
    // name is nobody's to unload.
    host.keeps("dev");
    dev.state.borrow().home.ok_or(Error::Invalid)
}

impl Dev {
    fn new(
        host: &Rc<Host>,
        table: Table,
        dir: &str,
        file: Option<&str>,
        line: Option<u64>,
        locator: &str,
    ) -> Self {
        // The ask `start` fills in once it knows what the file is.
        let ask = open::Ask {
            target: NONE,
            plugin: String::new(),
            name: file.map(ToString::to_string).unwrap_or_default(),
            line: line.unwrap_or(0),
            locator: String::from(locator),
        };
        let state = State {
            home: None,
            cells: BTreeMap::new(),
            handles: BTreeMap::new(),
            next: 1,
            client: Rd(0),
            dir: String::from(dir),
            display: [Vec::new(), Vec::new(), Vec::new()],
            exit: None,
            showtabline: 1,
            scrollbar: true,
            opening: None,
            keys: Stream { held: VecDeque::new(), first: 0 },
            pointer: pointer::Stream::new(),
            kinetic: false,
            panes: BTreeMap::from([(NONE, Pane::new(ask))]),
            model: model::Model::default(),
            bars: BTreeMap::new(),
            retaining: None,
            focus: None,
            theme: palette::preset(false),
        };
        Self {
            env: Store::default(),
            host: Rc::downgrade(host),
            table,
            buffers: Rc::new(Buffers::new(Rc::downgrade(host))),
            jobs: host.jobs.clone(),
            state: RefCell::new(state),
        }
    }

    /// One cell under `parent`, kept by what it is.
    fn add(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        name: &str,
        (flags, apis): (Flags, &[Decl]),
        held: Held,
    ) -> Result<Rd, Error> {
        let rd = ctx.register(DriverId(0), parent, Some(name))?;
        ctx.report(rd, flags, apis)?;
        self.state.borrow_mut().cells.insert(rd, held);
        Ok(rd)
    }

    /// What `h` is open on, and where it stands.
    fn slot(&self, h: u64) -> Result<(Held, Rd, u64), Error> {
        let s = self.state.borrow();
        let slot = s.handles.get(&h).ok_or(Error::Invalid)?;
        let held = *s.cells.get(&slot.rd).ok_or(Error::Gone)?;
        Ok((held, slot.rd, slot.at))
    }

    /// The bytes a cell that holds a record or a line of text answers.
    fn kept(&self, held: Held) -> Result<Vec<u8>, Error> {
        let s = self.state.borrow();
        Ok(match held {
            Held::Cwd => s.dir.clone().into_bytes(),
            Held::Clock => {
                encode(&self.host.upgrade().ok_or(Error::Gone)?.now())
            }
            Held::Showtabline => format!("{}\n", s.showtabline).into_bytes(),
            Held::Scrollbar => {
                format!("{}\n", u8::from(s.scrollbar)).into_bytes()
            }
            Held::Exit => s
                .exit
                .map_or_else(Vec::new, |code| format!("{code}").into_bytes()),
            Held::Within(window, PanePart::Ask) => encode(&s.pane(window)?.ask),
            Held::Within(window, PanePart::Size) => {
                encode(&s.pane(window)?.size)
            }
            Held::Within(window, PanePart::Current) => {
                s.pane(window)?.current.clone()
            }
            Held::Within(window, PanePart::Context) => {
                encode(&s.pane(window)?.context)
            }
            Held::Within(window, PanePart::Decoration) => {
                encode(&s.pane(window)?.decoration)
            }
            Held::TreeNode(node) => encode(&s.model.node(node)?),
            Held::Tab(tab) => encode(&s.model.tab(tab)?),
            Held::Theme => encode(&s.theme),
            Held::Preset(alternate) => encode(&palette::preset(alternate)),
            Held::Within(window, PanePart::Overlay) => clipped(
                s.pane(window)?.overlay.as_deref().unwrap_or_default(),
                &s.pane(window)?.size,
            )
            .into_bytes(),
            _ => return Err(Error::Unsupported),
        })
    }

    /// The view of the Plugin holding the region, forwarded.
    ///
    /// A whole read is one frame, and the swap an `open` asked for
    /// happens on either side of it: what was asked before this read
    /// at its head, and what the frame itself asked once the Plugin
    /// that asked has returned, so a key that gives the region away is
    /// answered by the Plugin it was given to. One ask per read: a
    /// Plugin that asks in its own first frame is served at the next.
    ///
    /// A region no Plugin holds reads empty and the Client draws what
    /// it drew before.
    fn viewed(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        at: u64,
        len: u32,
    ) -> Result<Vec<u8>, Error> {
        if at > 0 {
            return Ok(part(
                &self.state.borrow().pane(window)?.current,
                at,
                len as usize,
            ));
        }
        let bar = self.state.borrow().pane(window)?.bar;
        if let Some(root) = bar {
            return self.bar_frame(ctx, root, at, len as usize);
        }
        self.swapped(ctx, window)?;
        let bytes = self.forwarded(ctx, window)?;
        let bytes = if self.pending(window) {
            self.swapped(ctx, window)?;
            self.forwarded(ctx, window)?
        } else {
            bytes
        };
        let bytes = self.presented(window, 0, u32::MAX).unwrap_or(bytes);
        // The effectful View is read once by the drawer; chrome reads
        // the completed snapshot without advancing the editor again.
        self.snapshot(ctx, window, &bytes)?;
        Ok(part(&bytes, 0, len as usize))
    }

    fn presented(&self, window: Rd, at: u64, len: u32) -> Option<Vec<u8>> {
        let s = self.state.borrow();
        s.pane(window).ok()?.overlay.as_ref()?;
        let over = s
            .cells
            .iter()
            .find(|(_, held)| {
                **held == Held::Within(window, PanePart::Overlay)
            })?
            .0;
        let view = window::View {
            over: *over,
            top: 0,
            cursor: 0,
            shape: reovim_client_api::BLOCK,
            spans: Vec::new(),
            status: String::new(),
        };
        Some(part(&encode(&view), at, len as usize))
    }

    /// Whether the frame just read left an ask of its own.
    fn pending(&self, window: Rd) -> bool {
        self.state
            .borrow()
            .panes
            .get(&window)
            .is_some_and(|pane| pane.asked.is_some() || pane.back)
    }

    /// The read passed on to the Plugin holding the region.
    fn forwarded(&self, ctx: &dyn Calls, window: Rd) -> Result<Vec<u8>, Error> {
        let view = self
            .state
            .borrow()
            .pane(window)?
            .region
            .as_ref()
            .map(|region| region.view);
        let Some(view) = view else { return Ok(Vec::new()) };
        ops::whole(ctx, view)
    }

    /// What `open` or `back` left, acted on: one ask per step, and the
    /// last one stands.
    fn swapped(&self, ctx: &dyn Calls, window: Rd) -> Result<(), Error> {
        let (asked, back, keys) = {
            let mut s = self.state.borrow_mut();
            let keys = s
                .pane_mut(window)?
                .handoff
                .take()
                .unwrap_or(s.input_start(window)?);
            (
                s.pane_mut(window)?.asked.take(),
                core::mem::replace(&mut s.pane_mut(window)?.back, false),
                keys,
            )
        };
        if back {
            return self.stepped_back(ctx, window, keys);
        }
        let Some(ask) = asked else { return Ok(()) };
        self.shows(ctx, window, &ask, true, keys)
    }

    /// `back`: what the region was opened with before the last swap,
    /// shown again. Nowhere to go is the Plugin that asked having been
    /// the first thing shown, and the Client leaves as an exit of 0
    /// would end it.
    fn stepped_back(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        keys: InputStart,
    ) -> Result<(), Error> {
        let before = self.state.borrow_mut().pane_mut(window)?.before.take();
        let Some(ask) = before else {
            self.state.borrow_mut().exit = Some(0);
            return Ok(());
        };
        self.shows(ctx, window, &ask, false, keys)
    }

    /// The region given to the Plugin `ask` asks for, and what stands
    /// there if it cannot be given: the ask the region stood on, shown
    /// again, and a line in the log, as an ask no Plugin serves has.
    ///
    /// A name is one Module's, so the old Plugin goes before the new
    /// one comes and a swap that fails past that point has no old
    /// region left to keep. A region no Plugin holds takes no key and
    /// answers no frame, so leaving one empty is the one thing a
    /// failure here may not do; a swap that failed before the old
    /// Plugin let go has left everything where it was.
    ///
    /// `step` is a swap forward, which `back` then has a step to take;
    /// the step back takes none of its own.
    fn shows(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        ask: &open::Ask,
        step: bool,
        keys: InputStart,
    ) -> Result<(), Error> {
        let target = self.show_destination(ctx, window)?;
        let keys = if target == window {
            keys
        } else {
            self.state.borrow().input_start(target)?
        };
        let window = target;
        let stood = {
            let s = self.state.borrow();
            (s.pane(window)?.ask.clone(), s.pane(window)?.before.clone())
        };
        let Err(error) = self.given(ctx, window, ask, step, keys) else {
            return Ok(());
        };
        if self.state.borrow().pane(window)?.region.is_some() {
            return warned(ctx, ask, error);
        }
        // The region comes back before anything else is done about it,
        // and the step `back` would have taken with it.
        let _ = self.given(ctx, window, &stood.0, false, keys);
        self.state.borrow_mut().pane_mut(window)?.before = stood.1;
        warned(ctx, ask, error)?;
        if self.state.borrow().pane(window)?.region.is_none() {
            return Err(error);
        }
        Ok(())
    }

    /// The swap itself: the old Plugin unloaded, which closes what it
    /// held, and the new one loaded under its own name with the ask
    /// already in `windows/0/ask`, where it reads it at `start`.
    ///
    /// Nothing half-loaded is left behind: a Plugin that will not
    /// start is not loaded, and one that serves no view goes back out
    /// with its name.
    fn given(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        ask: &open::Ask,
        step: bool,
        keys: InputStart,
    ) -> Result<(), Error> {
        let Some((name, booted)) = self.served(ctx, ask)? else {
            return unserved(ctx, ask);
        };
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let old_ask = self.state.borrow().pane(window)?.ask.clone();
        self.state.borrow_mut().pane_mut(window)?.ask = ask.clone();
        let result =
            self.given_binding(ctx, &host, window, &name, booted, keys);
        let binding = match result {
            Ok(binding) => binding,
            Err(error) => {
                self.state.borrow_mut().pane_mut(window)?.ask = old_ask;
                return Err(error);
            }
        };
        self.activate_binding(window, &binding)?;
        let mut s = self.state.borrow_mut();
        let pane = s.pane_mut(window)?;
        let old = pane.region.replace(binding);
        if step && old.is_some() {
            pane.before = Some(old_ask);
        }
        pane.overlay = None;
        let parked = pane.parked.remove(&name);
        let retired = park_binding(pane, old);
        s.model.revision += 1;
        drop(s);
        for retired in parked.into_iter().chain(retired) {
            retire_binding(ctx, &host, &name, &retired)?;
        }
        self.bind_context(ctx, window)?;
        Ok(())
    }

    fn activate_binding(
        &self,
        window: Rd,
        binding: &Region,
    ) -> Result<(), Error> {
        let s = self.state.borrow();
        if s.model.active.focused != window {
            return Ok(());
        }
        let Some(previous) = s.pane(window)?.region.as_ref() else {
            return Ok(());
        };
        if previous.name == binding.name {
            return Ok(());
        }
        let old = previous.owner;
        drop(s);
        if let Some(owner) = old.filter(|owner| Some(*owner) != binding.owner) {
            self.activate_owner(owner, window)?;
        }
        if let Some(owner) = binding.owner {
            self.activate_owner(owner, window)?;
        }
        Ok(())
    }

    fn given_binding(
        &self,
        ctx: &dyn Calls,
        host: &Host,
        window: Rd,
        name: &str,
        booted: Booted,
        keys: InputStart,
    ) -> Result<Region, Error> {
        let known = self.known_binding(window, name)?;
        if let Some(owner) = known {
            let shown = self.owner_show(host, window, keys, owner)?;
            return Self::binding(ctx, name, Some(owner), shown.0, shown.1);
        }
        let legacy = self
            .state
            .borrow()
            .pane(window)?
            .region
            .as_ref()
            .filter(|region| region.name == name && region.owner.is_none())
            .map(|region| region.name.clone());
        if let Some(legacy) = legacy {
            self.state.borrow_mut().pane_mut(window)?.region.take();
            host.shed(&legacy)?;
        }
        let existing = ops::lookup(ctx, SELF, name).ok();
        let loaded = existing.is_none();
        let keyboard = if loaded {
            self.load_binding(ctx, host, window, name, booted, keys)?
        } else {
            None
        };
        let home = ops::lookup(ctx, SELF, name)?;
        let owner = owner_of(ctx, home)?;
        if existing.is_some() && owner.is_none() {
            return Err(Error::Unsupported);
        }
        let bound = self.opening(window, keys, || {
            initial_view(host, ctx, owner, home, window)
        });
        let rd = match bound {
            Ok(rd) => rd,
            Err(error) => {
                unload_failed(host, name, loaded)?;
                return Err(error);
            }
        };
        let binding = Self::binding(ctx, name, owner, rd.0, rd.1.or(keyboard))?;
        host.keeps(name);
        Ok(binding)
    }

    fn owner_show(
        &self,
        host: &Host,
        window: Rd,
        keys: InputStart,
        owner: Rd,
    ) -> Result<(Rd, Option<u64>), Error> {
        use reovim_client_api::windows::window_owner;
        let own = host.own();
        let mut calls: &dyn Calls = &own;
        let h = own.open(owner, Rights::WRITE)?;
        let shown = self.opening(window, keys, || {
            window_owner::Call(&mut calls, h).show(window)
        });
        ops::close(&own, h)?;
        shown
    }

    fn opening<T>(
        &self,
        window: Rd,
        keys: InputStart,
        run: impl FnOnce() -> Result<T, Error>,
    ) -> Result<(T, Option<u64>), Error> {
        let before = self.state.borrow_mut().opening.replace(input::Opening {
            window,
            keys,
            keyboard: None,
        });
        let result = run();
        let opened =
            core::mem::replace(&mut self.state.borrow_mut().opening, before)
                .and_then(|opening| opening.keyboard);
        result.map(|result| (result, opened))
    }

    fn known_binding(
        &self,
        window: Rd,
        name: &str,
    ) -> Result<Option<Rd>, Error> {
        let s = self.state.borrow();
        let pane = s.pane(window)?;
        Ok(pane
            .region
            .as_ref()
            .filter(|region| region.name == name)
            .or_else(|| pane.parked.get(name))
            .and_then(|region| region.owner))
    }

    fn binding(
        ctx: &dyn Calls,
        name: &str,
        owner: Option<Rd>,
        rd: Rd,
        keyboard: Option<u64>,
    ) -> Result<Region, Error> {
        let home = ops::parent(ctx, rd)?;
        let over =
            if owner.is_some() { binding_over(ctx, home)? } else { NONE };
        Ok(Region {
            name: String::from(name),
            view: ctx.open(rd, Rights::READ)?,
            rd,
            owner,
            over,
            keyboard,
        })
    }

    fn load_binding(
        &self,
        _ctx: &dyn Calls,
        host: &Host,
        window: Rd,
        name: &str,
        booted: Booted,
        keys: InputStart,
    ) -> Result<Option<u64>, Error> {
        self.opening(window, keys, || {
            host.load(name, booted.module, booted.drivers)
        })
        .map(|(_, keyboard)| keyboard)
    }

    /// What the table gives for `ask`: the Plugin its name stands for,
    /// or the one the target's shape stands for.
    fn served(
        &self,
        ctx: &dyn Calls,
        ask: &open::Ask,
    ) -> Result<Option<(String, Booted)>, Error> {
        if ask.plugin.is_empty() {
            return Ok((self.table)(want_of(ctx, ask.target)?));
        }
        Ok((self.table)(Want::Named(&ask.plugin)))
    }

    /// The key codes of one write appended to the stream, stamped
    /// here: `when` is the Host's clock and `source` the rd of whoever
    /// wrote it, neither of them the writer's to say. A write is any
    /// number of codes, so a line typed from another Client is one op.
    fn typed(&self, buf: &[u8]) -> Result<usize, Error> {
        // Whole codes or none: half a key is no key, so a write that
        // is no run of them leaves the stream where it was.
        let (codes, rest) = buf.as_chunks::<KEY>();
        if !rest.is_empty() {
            return Err(Error::Invalid);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let when = host.now();
        let mut s = self.state.borrow_mut();
        let source = s.client;
        for code in codes {
            let key = u64::from_le_bytes(*code);
            let press = keyboard::Press { key, when, source };
            s.pressed(press)?;
        }
        Ok(buf.len())
    }

    /// One answer per handle: the read at 0 makes what the cell holds
    /// and keeps it for this handle, and every read past it is served
    /// from that. So a whole read is one frame however many chunks it
    /// takes and whatever was drawn between them, and one set of the
    /// wire's numbers however far they moved while it was read.
    fn snapped(
        &self,
        h: u64,
        at: u64,
        len: usize,
        made: impl FnOnce() -> Result<Vec<u8>, Error>,
    ) -> Result<Vec<u8>, Error> {
        if at == 0 {
            let whole = made()?;
            let mut s = self.state.borrow_mut();
            s.handles.get_mut(&h).ok_or(Error::Invalid)?.snap = whole;
        }
        let s = self.state.borrow();
        let slot = s.handles.get(&h).ok_or(Error::Invalid)?;
        Ok(part(&slot.snap, at, len))
    }

    /// The five numbers of the wire, made as the three of
    /// `/sys/info/mem` are and kept nowhere: reading twice is what a
    /// change is seen by.
    ///
    /// The borrow of the wire is taken and dropped here. A read of a
    /// Plugin's own stands at depth one with the wire free, and a
    /// served read runs from `Host::serve` after it has let the wire
    /// go, so both reach this and neither holds it twice.
    fn carried(&self) -> Result<Vec<u8>, Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let link = host.wire().link();
        let said = format!(
            "messages {}\nbytes_out {}\nbytes_in {}\nlast_us {}\nworst_us {}",
            link.messages,
            link.bytes_out,
            link.bytes_in,
            link.last_us,
            link.worst_us,
        );
        Ok(said.into_bytes())
    }

    /// The code the Client leaves with, in decimal; an empty write is
    /// none, so a Plugin that changed its mind can take it back.
    fn ending(&self, buf: &[u8]) -> Result<usize, Error> {
        let text = core::str::from_utf8(buf).map_err(|_| Error::Invalid)?;
        let text = text.trim();
        let given: Option<u64> = (!text.is_empty())
            .then(|| text.parse())
            .transpose()
            .map_err(|_| Error::Invalid)?;
        let code = given.map(|code| u8::try_from(code).unwrap_or(u8::MAX));
        self.state.borrow_mut().exit = code;
        Ok(buf.len())
    }
}

impl Module for Dev {
    /// The cells, in the order `ls` shows them, and the ask the Client
    /// was started with: the file it names resolved, and with it the
    /// name a region over nothing would write.
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        use reovim_client_api::windows::windows;
        let opened = [open::decl()];
        let read = (Flags::READ, &[][..]);
        let rw = (Flags::READ.union(Flags::WRITE), &[][..]);
        let dir = (Flags::READ.union(Flags::CONTAINER), &[][..]);
        self.buffers.start(ctx, home)?;
        self.jobs.install(ctx, home)?;
        self.add(
            ctx,
            SELF,
            "env",
            (Flags::READ.union(Flags::WRITE), &[env::decl()]),
            Held::Env,
        )?;
        let clipboard =
            self.add(ctx, home, "clipboard", rw, Held::Clipboard)?;
        ctx.report(clipboard, rw.0, &[reovim_client_api::clipboard::decl()])?;
        self.add(ctx, home, "cwd", read, Held::Cwd)?;
        let display = self.add(ctx, home, "display", dir, Held::Dir)?;
        let screen = self.add(ctx, display, "0", dir, Held::Dir)?;
        self.add(ctx, screen, "text", rw, Held::Display(Part::Text))?;
        let options = self.add(ctx, screen, "options", dir, Held::Dir)?;
        self.add(ctx, options, "showtabline", rw, Held::Showtabline)?;
        self.add(ctx, options, "scrollbar", rw, Held::Scrollbar)?;
        let info = self.add(ctx, screen, "info", dir, Held::Dir)?;
        self.add(ctx, info, "rows", rw, Held::Display(Part::Rows))?;
        self.add(ctx, info, "cols", rw, Held::Display(Part::Cols))?;
        let theme = self.add(
            ctx,
            home,
            "theme",
            (
                Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
                &[theme::decl()],
            ),
            Held::Theme,
        )?;
        self.add(ctx, theme, "default", read, Held::Preset(false))?;
        self.add(ctx, theme, "alternate", read, Held::Preset(true))?;
        self.add(ctx, home, "exit", rw, Held::Exit)?;
        let input = self.add(ctx, home, "input", dir, Held::Dir)?;
        self.add(
            ctx,
            input,
            "keyboard",
            (rw.0, &[reovim_client_api::keyboard_consumer::decl()]),
            Held::Keyboard,
        )?;
        self.pointer_cells(ctx, home, input)?;
        self.add(ctx, home, "clock", read, Held::Clock)?;
        self.add(ctx, home, "link", read, Held::Link)?;
        self.add(ctx, home, "present", read, Held::Present)?;
        self.add(ctx, home, "open", (Flags::WRITE, &opened), Held::Open)?;
        self.add(
            ctx,
            home,
            "regions",
            (
                Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
                &[regions::decl()],
            ),
            Held::Regions,
        )?;
        let windows = self.add(
            ctx,
            home,
            "windows",
            (
                Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
                &[
                    windows::decl(),
                    reovim_client_api::windows::command_line::decl(),
                ],
            ),
            Held::Manager,
        )?;
        let ask =
            self.state.borrow_mut().panes.remove(&NONE).ok_or(Error::Gone)?.ask;
        let zero = self.window_cells(ctx, windows, "0", ask)?;
        self.install_model(ctx, home, windows, zero)?;
        let window = zero;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let client = host.wire().cid();
        let name = {
            let mut s = self.state.borrow_mut();
            s.home = Some(home);
            s.client = client;
            core::mem::take(&mut s.pane_mut(window)?.ask.name)
        };
        let target = file_rd(ctx, &name)?;
        let mut s = self.state.borrow_mut();
        // A file that is there needs no making; one that is not is the
        // name a first write makes.
        s.pane_mut(window)?.ask.name =
            if target.is_some() { String::new() } else { name };
        s.pane_mut(window)?.ask.target = target.unwrap_or(NONE);
        s.pane_mut(window)?.asked = Some(s.pane_mut(window)?.ask.clone());
        s.pane_mut(window)?.handoff = Some(s.input_start(window)?);
        Ok(())
    }
}

impl Driver for Dev {
    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let mut s = self.state.borrow_mut();
        let h = s.next;
        s.next += 1;
        let at = s.opened_at(rd);
        let lease = s.retaining == Some(rd);
        let primary_window = s.opened_keyboard(h, rd, rights);
        s.handles.insert(
            h,
            Slot {
                rd,
                at,
                acknowledged: at,
                primary_window,
                snap: Vec::new(),
                lease,
            },
        );
        Reply::ok(h)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.reading(ctx, h, at, len).into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        self.writing(ctx, h, at, buf).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let Ok((held, rd, _)) = self.slot(h) else {
            return Reply::err(Error::Invalid);
        };
        match held {
            Held::Keyboard | Held::Within(_, PanePart::Keyboard)
                if api == reovim_client_api::keyboard_consumer::hash() =>
            {
                reovim_client_api::keyboard_consumer::dispatch(
                    &input::Consumer { dev: self, handle: h },
                    ctx,
                    rd,
                    method,
                    input,
                )
            }
            Held::Clipboard if api == reovim_client_api::clipboard::hash() => {
                reovim_client_api::clipboard::dispatch(
                    &*self.jobs,
                    ctx,
                    rd,
                    method,
                    input,
                )
            }
            Held::Manager
                if api == reovim_client_api::windows::command_line::hash() =>
            {
                reovim_client_api::windows::command_line::dispatch(
                    self, ctx, rd, method, input,
                )
            }
            Held::Manager => reovim_client_api::windows::windows::dispatch(
                self, ctx, rd, method, input,
            ),
            Held::Tabs => reovim_client_api::windows::tabs::dispatch(
                self, ctx, rd, method, input,
            ),
            Held::Scrolling => reovim_client_api::windows::scrolling::dispatch(
                self, ctx, rd, method, input,
            ),
            Held::Open => open::dispatch(self, ctx, rd, method, input),
            Held::Env => env::dispatch(&self.env, ctx, rd, method, input),
            Held::Within(_, PanePart::Window) => {
                window::dispatch(self, ctx, rd, method, input)
            }
            Held::Within(window, PanePart::Decoration) => {
                reovim_client_api::windows::window_looks::dispatch(
                    &decoration::Decoration { dev: self, window },
                    ctx,
                    rd,
                    method,
                    input,
                )
            }
            Held::Within(_, PanePart::Layout)
                if api == reovim_client_api::windows::pointer_rows::hash() =>
            {
                reovim_client_api::windows::pointer_rows::dispatch(
                    self, ctx, rd, method, input,
                )
            }
            Held::Within(_, PanePart::Layout) => {
                rows::dispatch(self, ctx, rd, method, input)
            }
            Held::Theme => theme::dispatch(self, ctx, rd, method, input),
            Held::Regions => regions::dispatch(self, ctx, rd, method, input),
            Held::Attached(root, chrome::Part::View) => {
                self.bar_call(ctx, root, api, method, input)
            }
            _ => Err(Error::Unsupported),
        }
        .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        let slot = self.state.borrow_mut().handles.remove(&h);
        slot.filter(|slot| slot.lease)
            .map_or(Ok(()), |slot| self.detach(ctx, slot.rd))
            .into()
    }
}

impl rows::Api for Dev {
    fn advance(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: rows::Move,
    ) -> Result<rows::Position, Error> {
        let h = self.layout_provider(rd)?;
        rows::Call(&mut ctx, h).advance(request)
    }
}

impl window::Api for Dev {
    fn layout(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        provider: Rd,
    ) -> Result<(), Error> {
        if self.state.borrow().pane(window)?.layout.is_some() {
            return Err(Error::Busy);
        }
        let info = ops::info(ctx, provider)?;
        if !info.apis.contains(&rows::decl().hash()) {
            return Err(Error::Invalid);
        }
        let rights = if info.flags.contains(Flags::WRITE)
            && info
                .apis
                .contains(&reovim_client_api::windows::pointer_rows::hash())
        {
            Rights::READ.union(Rights::WRITE)
        } else {
            Rights::READ
        };
        let h = ctx.open(provider, rights)?;
        self.state.borrow_mut().pane_mut(window)?.layout = Some(h);
        Ok(())
    }

    fn paint(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        text: String,
    ) -> Result<(), Error> {
        let overlay = ops::lookup(ctx, window, "overlay")?;
        self.state.borrow_mut().pane_mut(window)?.overlay = Some(text);
        ctx.changed(overlay, Kind::Modify)?;
        ctx.changed(window, Kind::Modify)
    }

    fn clear(&self, ctx: &dyn Calls, window: Rd) -> Result<(), Error> {
        if self.state.borrow_mut().pane_mut(window)?.overlay.take().is_some() {
            ctx.changed(window, Kind::Modify)?;
        }
        Ok(())
    }
}

impl open::Api for Dev {
    fn open(&self, _: &dyn Calls, _: Rd, ask: open::Ask) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        let window = s.model.active.focused;
        let end = s.input_start(window)?;
        s.pane_mut(window)?.handoff.get_or_insert(end);
        s.pane_mut(window)?.asked = Some(ask);
        Ok(())
    }

    fn back(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        let window = s.model.active.focused;
        let end = s.input_start(window)?;
        s.pane_mut(window)?.handoff.get_or_insert(end);
        s.pane_mut(window)?.back = true;
        Ok(())
    }
}

impl Dev {
    /// Read the whole:
    fn reading(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let (held, _, _) = self.slot(h)?;
        match held {
            Held::Pointer => self.pointer_read(h, len),
            Held::Keyboard | Held::Within(_, PanePart::Keyboard) => {
                self.pressed(h, len)
            }
            Held::Attached(root, part) => {
                self.bar_read(ctx, h, root, part, at, len)
            }
            Held::Within(window, PanePart::Kind) => {
                let (_, source) = self
                    .state
                    .borrow()
                    .pane(window)?
                    .kind
                    .ok_or(Error::Gone)?;
                Ok(part(&ops::bytes(ctx, source)?, at, len))
            }
            Held::Within(window, PanePart::View) => self.viewed(
                ctx,
                window,
                at,
                u32::try_from(len).unwrap_or(u32::MAX),
            ),
            Held::Display(part) => {
                self.snapped(h, at, len, || Ok(self.state.borrow().shown(part)))
            }
            Held::Link => self.snapped(h, at, len, || self.carried()),
            Held::Present => self.snapped(h, at, len, || {
                Ok(self
                    .host
                    .upgrade()
                    .ok_or(Error::Gone)?
                    .presentation()
                    .into_bytes())
            }),
            // Each read asks the machine: the cell holds nothing.
            Held::Clipboard => {
                self.snapped(h, at, len, || self.jobs.read_clipboard(ctx))
            }
            Held::Open
            | Held::Dir
            | Held::Within(_, PanePart::Window | PanePart::Dir)
            | Held::Manager
            | Held::Tabs
            | Held::Regions => Err(Error::Unsupported),
            kept => Ok(part(&self.kept(kept)?, at, len)),
        }
    }

    fn tabline_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value: u8 = core::str::from_utf8(bytes)
            .map_err(|_| Error::Invalid)?
            .trim()
            .parse()
            .map_err(|_| Error::Invalid)?;
        if value > 2 {
            return Err(Error::Invalid);
        }
        let previous =
            core::mem::replace(&mut self.state.borrow_mut().showtabline, value);
        if previous != value {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes.len())
    }

    fn scrollbar_option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let value = match bytes.trim_ascii() {
            b"0" => false,
            b"1" => true,
            _ => return Err(Error::Invalid),
        };
        let previous =
            core::mem::replace(&mut self.state.borrow_mut().scrollbar, value);
        if previous != value {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes.len())
    }

    fn writing(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Result<usize, Error> {
        let (held, rd, _) = self.slot(h)?;
        match held {
            Held::Attached(root, part) => {
                self.bar_write(ctx, root, part, rd, at, buf)
            }
            Held::Keyboard => self.typed(buf),
            Held::Pointer if at == 0 => self.pointer_write(ctx, rd, buf),
            Held::Exit => self.ending(buf),
            Held::Showtabline if at == 0 => self.tabline_option(ctx, rd, buf),
            Held::Scrollbar if at == 0 => self.scrollbar_option(ctx, rd, buf),
            // The size the region is drawn for, which the tui writes
            // and a Plugin following the cell is told of, as it is
            // told of a frame.
            Held::Within(window, PanePart::Size) => {
                self.window_size(ctx, window, decode(buf)?)?;
                ctx.changed(rd, Kind::Modify)?;
                let overlay = cell::resolve(ctx, rd, "../overlay")?;
                ctx.changed(overlay, Kind::Modify)?;
                Ok(buf.len())
            }
            // The frame, or a fact of the display's own size, whole,
            // at 0 only. The announcement is what a remote follower
            // wakes on; with no handle watching, the Host keeps
            // nothing, so a frame nobody reads costs the write and no
            // more.
            Held::Display(part) if at == 0 => {
                self.state.borrow_mut().set(part, buf.to_vec());
                ctx.changed(rd, Kind::Modify)?;
                Ok(buf.len())
            }
            // The bytes whole, at 0 only: the machine takes no offset.
            Held::Clipboard if at == 0 => {
                self.jobs.write_clipboard(ctx, buf).map(|()| buf.len())
            }
            Held::Pointer
            | Held::Clipboard
            | Held::Scrollbar
            | Held::Display(_) => Err(Error::Invalid),
            _ => Err(Error::Unsupported),
        }
    }
}

/// An ask the table has no Plugin for: the region stays as it is and
/// the log says so, `open` carrying no answer back to the Plugin that
/// asked.
fn unserved(ctx: &dyn Calls, ask: &open::Ask) -> Result<(), Error> {
    warned(ctx, ask, Error::Unsupported)
}

/// An ask the region was not given to, and why, in the log: the one
/// place it is said, `open` carrying no answer back.
fn warned(ctx: &dyn Calls, ask: &open::Ask, error: Error) -> Result<(), Error> {
    let path = if ask.name.is_empty() {
        let path = ops::where_is(ctx, ask.target)
            .unwrap_or_else(|_| String::from("resource"));
        path.strip_prefix("/module/fs/root/")
            .and_then(|file| file.rsplit('/').next())
            .unwrap_or(&path)
            .into()
    } else {
        ask.name.clone()
    };
    let said = if ask.plugin.is_empty() {
        format!("{WARN}open {path}: {error:?}")
    } else {
        format!("{WARN}open {path} with {}: {error:?}", ask.plugin)
    };
    let entry = cell::resolve(ctx, ROOT, "/sys/log")?;
    ops::put(ctx, entry, said.into_bytes()).map(|_| ())
}

/// What the table is asked for an rd: the Plugin of a Container, or the
/// Plugin of a cell, nothing on disk being a cell's shape too.
fn want_of(ctx: &dyn Calls, target: Rd) -> Result<Want<'static>, Error> {
    if target == NONE {
        return Ok(Want::Cell);
    }
    let flags = ops::info(ctx, target)?.flags;
    if flags.contains(Flags::CONTAINER) {
        return Ok(Want::Container);
    }
    Ok(Want::Cell)
}

/// The rd of `file`, a name under the root, or `None` when there is no
/// such file: what a region over nothing is opened for. The two ways
/// the tree says nothing is there are a name not on disk and a name
/// below a file.
fn file_rd(ctx: &dyn Calls, file: &str) -> Result<Option<Rd>, Error> {
    if file.is_empty() {
        return Ok(None);
    }
    match cell::resolve(ctx, ROOT, &format!("{MIRROR}/{file}")) {
        Err(Error::Gone | Error::Unsupported) => Ok(None),
        found => found.map(Some),
    }
}

/// Clip at cell boundaries; expand tabs and omit terminal controls.
fn clipped(text: &str, size: &window::Size) -> String {
    text.lines()
        .take(usize::try_from(size.rows).unwrap_or(usize::MAX))
        .map(|line| clipped_line(line, size.cols))
        .collect::<Vec<_>>()
        .join("\n")
}

fn clipped_line(line: &str, cols: u64) -> String {
    let mut out = String::new();
    let mut col = 0;
    for c in line.chars().filter(|c| !c.is_control() || *c == '\t') {
        let width = if c == '\t' {
            8 - col % 8
        } else {
            reovim_client_api::width(c) as u64
        };
        if width > cols.saturating_sub(col) {
            break;
        }
        if c == '\t' {
            out.extend(core::iter::repeat_n(
                ' ',
                usize::try_from(width).unwrap_or(0),
            ));
        } else {
            out.push(c);
        }
        col += width;
    }
    out
}

fn owner_of(ctx: &dyn Calls, home: Rd) -> Result<Option<Rd>, Error> {
    use reovim_client_api::windows::window_owner;
    match ops::lookup(ctx, home, "windows") {
        Ok(rd) => Ok(ops::info(ctx, rd)?
            .apis
            .contains(&window_owner::hash())
            .then_some(rd)),
        Err(Error::Invalid) => Ok(None),
        Err(error) => Err(error),
    }
}

fn initial_view(
    host: &Host,
    ctx: &dyn Calls,
    owner: Option<Rd>,
    home: Rd,
    window: Rd,
) -> Result<Rd, Error> {
    use reovim_client_api::windows::window_owner;
    let Some(owner) = owner else { return ops::lookup(ctx, home, "view") };
    let own = host.own();
    let h = own.open(owner, Rights::WRITE)?;
    let mut calls: &dyn Calls = &own;
    let result = window_owner::Call(&mut calls, h)
        .attach(window_owner::Attach { window, origin: NONE });
    ops::close(&own, h)?;
    result
}

fn park_binding(pane: &mut Pane, old: Option<Region>) -> Option<Region> {
    let old = old?;
    let changed =
        pane.region.as_ref().is_some_and(|region| region.name != old.name);
    if changed && old.owner.is_some() {
        return pane.parked.insert(old.name.clone(), old);
    }
    Some(old)
}

fn retire_binding(
    ctx: &dyn Calls,
    host: &Host,
    next: &str,
    old: &Region,
) -> Result<(), Error> {
    ops::close(ctx, old.view)?;
    if old.owner.is_none() && old.name != next {
        host.shed(&old.name)?;
    }
    Ok(())
}

fn unload_failed(host: &Host, name: &str, loaded: bool) -> Result<(), Error> {
    if loaded {
        host.shed(name)?;
    }
    Ok(())
}

fn binding_over(ctx: &dyn Calls, home: Rd) -> Result<Rd, Error> {
    let rd = ops::lookup(ctx, home, "over")?;
    decode(&ops::bytes(ctx, rd)?)
}
