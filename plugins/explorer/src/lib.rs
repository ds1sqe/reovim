#![no_std]
#![forbid(unsafe_code)]
//! The explorer: a Container listed in a Buffer of its own, and the
//! few keys that walk it; a Module a Client loads.
//!
//! A Container is whatever the tree says is one, and its listing is
//! `children`, `info` and the
//! name each child has under it: `../` first where there is a parent,
//! then the Containers with a `/` after the name, then the cells,
//! each span a Container bold blue and a cell that offers an api
//! green, the same rule a listing colors names by. The listing goes
//! into a scratch draft of `/self/dev/buffers`, whole, so a refill is
//! one write and no wire message, and the View names that draft,
//! which is what the Client lays out.
//!
//! Nothing here opens what it lists. Enter asks the Client to show the
//! entry under the cursor, naming no Plugin, so which Plugin a
//! directory or a file gets is the Client's table's; `-` asks for the
//! parent the same way. The keys are netrw's hand-full, not an engine.
//! `a` asks the shared minibuffer for a name, then uses the directory's
//! declared Fs create or mkdir operation under WRITE. A trailing slash
//! chooses a directory. Success selects the returned Resource; failures
//! enter the Plugin's message stream for notifications.
//!
//! A whole read of `view` is one frame, and
//! the frame is where the work happens. The keys it has not taken, what
//! changed under the Container since its last frame, and the View.
//! `prompt` serves minibuffer callbacks; `messages` is sequence-addressed.

extern crate alloc;

mod creating;
mod provider;
pub use provider::provider;

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};

use reovim_client_api::chrome::prompt;
use reovim_client_api::windows::command_line;
use reovim_client_api::{BLOCK, BLUE, GREEN, Key, NONE, keyboard, window};
use reovim_client_region::{Surface, count, drafted};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Event, Flags, Handle, Hash, Kind,
    Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, encode, ops, walk::ROOT};
use reovim_text_api::text;

/// What the prompt says to a line that is no command of the
/// explorer's, as nvim says it.
const E492: &str = "E492: Not an editor command: ";

/// The most letters of a paste that go to a line of the Client's, one more
/// than it takes, so it says when there are too many.
const LINE: usize = 4097;

/// The explorer, ready for a Client to load.
#[must_use]
pub fn boot() -> Booted {
    pasting(|_| String::new())
}

/// The explorer of [`boot`], told by `line` which line goes in where a paste
/// is typed: the first of the text that [`Key::Paste`] has the number of.
///
/// ```
/// let booted = reovim_plugin_explorer::pasting(|_| "a line".into());
/// assert_eq!(booted.drivers.len(), 1);
/// ```
#[must_use]
pub fn pasting(line: impl Fn(u32) -> String + 'static) -> Booted {
    let explorer = Loaded { pasted: Some(Box::new(line)), ..Loaded::default() };
    let explorer = Rc::new(explorer);
    Booted { module: explorer.clone(), drivers: alloc::vec![explorer] }
}

/// One line of the listing: what it is called, what Enter opens, and
/// whether it is itself a Container.
#[derive(PartialEq, Eq)]
struct Entry {
    /// What Enter asks the Client to show: the child, or the parent
    /// for `../`. Fs snapshots defer name lookup with NONE.
    rd: Rd,
    /// The name under the Container; `..` for the parent.
    name: String,
    /// A Container is shown with a `/` after its name.
    container: bool,
    /// A cell that offers an api, colored the same as a listing colors
    /// one.
    api: bool,
}

impl Entry {
    /// The line the listing shows for it.
    fn line(&self) -> String {
        let slash = if self.container { "/" } else { "" };
        format!("{}{slash}", self.name)
    }

    /// What that line takes, its newline apart.
    fn bytes(&self) -> usize {
        self.name.len() + usize::from(self.container)
    }

    /// A Container bold blue, a cell that offers an api green, else
    /// none — the same rule a listing colors names by.
    const fn style(&self) -> Option<u64> {
        if self.container {
            Some(BLUE)
        } else if self.api {
            Some(GREEN)
        } else {
            None
        }
    }
}

/// A Container listed in a Buffer of the explorer's own.
///
/// `start` takes the rd the region was opened on, which is a Container
/// or the region is none of the explorer's; everything after it is the
/// selection, the rows the region has, and the `:` line while one is
/// being typed.
#[derive(Default)]
struct Explorer {
    /// The Container listed, and watched for what appears under it.
    dir: Option<Rd>,
    /// The scratch Buffer the listing is in, and the handle on it.
    buffer: Option<Rd>,
    h: Option<Handle>,
    /// What that Buffer holds, in bytes: what the next refill replaces.
    len: u64,
    entries: Vec<Entry>,
    /// The selected entry, and the first one shown.
    at: usize,
    top: usize,
    /// The rows the region has, as `size` last said.
    rows: usize,
    /// The `:` line without its colon, while one is being typed.
    prompt: Option<String>,
    /// What the status says until the next key.
    message: String,
    /// A `g` seen, waiting for the second one.
    half_g: bool,
    /// Where it stands in the one stream of events.
    cursor: u64,
}

/// The explorer's state behind one `RefCell`: no borrow of it outlives
/// an op, so a Driver that re-enters finds it free.
#[derive(Default)]
struct Loaded {
    state: RefCell<Explorer>,
    surface: Surface,
    /// See [`pasting`].
    pasted: Option<Box<dyn Fn(u32) -> String>>,
    prompt: OnceCell<Rd>,
    regions: OnceCell<Rd>,
    creating: Cell<bool>,
    messages: reovim_client_region::messages::Stream,
}

impl Module for Loaded {
    /// The Container the region was opened on, listed: a scratch
    /// Buffer of its own, a watch on the Container, and the one cell a
    /// Plugin serves, `view`.
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.start(ctx, home)?;
        self.messages.start(ctx, home)?;
        let prompt = ctx.register(DriverId(0), home, Some("prompt"))?;
        ctx.report(prompt, Flags::READ.union(Flags::WRITE), &[prompt::decl()])?;
        self.prompt.set(prompt).map_err(|_| Error::Busy)?;
        self.bind_regions(ctx)?;
        let dir = self.surface.region()?.ask(ctx)?.target;
        container(ctx, dir)?;
        let buffer = drafted(ctx, None)?;
        let rights = Rights::READ.union(Rights::WRITE);
        let h = ctx.open(buffer, rights)?;
        ops::watch(ctx, dir)?;
        let mut it = self.state.borrow_mut();
        it.dir = Some(dir);
        it.buffer = Some(buffer);
        it.h = Some(h);
        drop(it);
        self.sized(ctx)?;
        self.fill(ctx)?;
        // Where the stream stands once the first listing is in: a
        // cursor of 0 against a ring that never reached it is one
        // Overflow, and what the listing itself registered under the
        // Container is already in it.
        let (_, cursor) = ops::since(ctx, 0)?;
        self.state.borrow_mut().cursor = cursor;
        Ok(())
    }
}

impl Driver for Loaded {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if let Some(result) = self.messages.read(Rd(cookie), at, len) {
            return result.into();
        }
        self.surface.read(at, len, || self.framed(ctx))
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == prompt::hash() && self.prompt.get() == Some(&Rd(cookie)) {
            return prompt::dispatch(self, ctx, Rd(cookie), number, input)
                .into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl Loaded {
    /// One frame: every key it has not taken, what appeared or went
    /// under the Container since the last one, the rows it has now,
    /// and the View.
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let keys = self.surface.region()?.keys(ctx)?;
        for press in &keys {
            self.input(ctx, press)?;
        }
        self.changed(ctx)?;
        self.sized(ctx)?;
        Ok(encode(&self.state.borrow_mut().view()))
    }

    fn input(
        &self,
        ctx: &dyn Calls,
        press: &keyboard::Press,
    ) -> Result<(), Error> {
        let key = Key::of(press.key);
        if self.routed(ctx, press.clone())? {
            let line = self.line_of(key);
            let codes = line.chars().take(LINE).map(|c| Key::Char(c).code());
            let mut presses =
                codes.map(|key| keyboard::Press { key, ..press.clone() });
            return presses
                .try_for_each(|press| self.routed(ctx, press).map(|_| ()));
        }
        let Some(key) = key else { return Ok(()) };
        self.state.borrow_mut().message = String::new();
        self.pressed(ctx, key)
    }

    /// The line a paste puts in; empty for any other key.
    fn line_of(&self, key: Option<Key>) -> String {
        match (key, &self.pasted) {
            (Some(Key::Paste(number)), Some(line)) => line(number),
            _ => String::new(),
        }
    }

    /// A child that appeared, went or was renamed under the Container
    /// is a listing that has moved, and so is a ring that overflowed
    /// past the explorer, which names no rd of its own and stands for
    /// whatever was dropped. The Container's own going leaves the last
    /// listing where it is: the tree says so at the next key that asks
    /// it anything.
    fn changed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let cursor = self.state.borrow().cursor;
        let (events, next) = ops::since(ctx, cursor)?;
        if !self.state.borrow_mut().moved(next, &events) {
            return Ok(());
        }
        self.fill(ctx)
    }

    /// The rows the bound window's Size declares.
    fn sized(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let rows = self.surface.region()?.size(ctx)?.rows;
        self.state.borrow_mut().rows = count(rows);
        Ok(())
    }

    /// One key: the prompt's while one is open, the second half of a
    /// `gg`, or the listing's own.
    fn pressed(&self, ctx: &dyn Calls, key: Key) -> Result<(), Error> {
        let pasted = self.line_of(Some(key));
        let mut it = self.state.borrow_mut();
        if let Some(line) = &mut it.prompt {
            line.push_str(&pasted);
            let line = it.typed(key);
            drop(it);
            return line.map_or(Ok(()), |line| self.ran(ctx, &line));
        }
        if core::mem::take(&mut it.half_g) {
            it.after_g(key);
            return Ok(());
        }
        match key {
            Key::Char('j') | Key::Down => it.at = it.below(),
            Key::Char('k') | Key::Up => it.at = it.at.saturating_sub(1),
            Key::Char('G') => it.at = it.last(),
            Key::Char('g') => it.half_g = true,
            Key::Char(':') => it.prompt = Some(String::new()),
            Key::Char('a') => {
                drop(it);
                let result = self.create_prompt(ctx);
                return self.creation_result(ctx, result);
            }
            Key::Char('-') => {
                let dir = it.dir;
                drop(it);
                return self.parent(ctx, dir);
            }
            Key::Enter => {
                let entry = it.entries.get(it.at).map(|entry| entry.rd);
                drop(it);
                return entry.map_or(Ok(()), |rd| self.asks(ctx, rd));
            }
            _ => {}
        }
        Ok(())
    }

    /// Forward a raw line in the focused window’s context.
    fn ran(&self, ctx: &dyn Calls, line: &str) -> Result<(), Error> {
        if line.is_empty() {
            return Ok(());
        }
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        let window = self.surface.region()?.root(ctx)?;
        let h = ctx.open(manager, Rights::WRITE)?;
        let result = command_line::Call(&mut &*ctx, h)
            .submit(command_line::Line { window, text: line.into() });
        ops::close(ctx, h)?;
        self.state.borrow_mut().message = match result {
            Ok(()) => String::new(),
            Err(Error::Unsupported) if matches!(line, "q" | "q!") => {
                return self.surface.region()?.ends(ctx, 0);
            }
            Err(Error::Unsupported) => format!("{E492}{line}"),
            Err(error) => format!("command: {error:?}"),
        };
        Ok(())
    }

    /// `-`: the Container above this one, which the tree's root has
    /// not got.
    fn parent(&self, ctx: &dyn Calls, dir: Option<Rd>) -> Result<(), Error> {
        let Some(dir) = dir else { return Ok(()) };
        let Some(parent) = parent_of(ctx, dir)? else { return Ok(()) };
        self.asks(ctx, parent)
    }

    /// `open` naming no Plugin: which one `target` is shown in is the
    /// Client's table's, and the region is swapped at the next frame.
    fn asks(&self, ctx: &dyn Calls, target: Rd) -> Result<(), Error> {
        self.surface.region()?.opens(ctx, target, "")
    }

    /// The listing read again and written whole, so that a refill is
    /// one revision. The selection stays on the name it was on while
    /// that name is still there, and is clamped where it is not.
    fn fill(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let Some(dir) = self.state.borrow().dir else { return Ok(()) };
        let was = {
            let it = self.state.borrow();
            it.entries.get(it.at).map(|entry| entry.name.clone())
        };
        let entries = listing(ctx, dir)?;
        let (h, edit) = {
            let mut it = self.state.borrow_mut();
            it.entries = entries;
            it.at = kept(&it.entries, was.as_deref(), it.at);
            let text = shown(&it.entries);
            let len = core::mem::replace(&mut it.len, text.len() as u64);
            (it.h.ok_or(Error::Closed)?, text::Edit { at: 0, len, text })
        };
        text::Call(&mut ctx, h).replace(edit)
    }
}

impl Explorer {
    /// Whether the events say the listing moved, the cursor taken on
    /// either way.
    fn moved(&mut self, next: u64, events: &[Event]) -> bool {
        self.cursor = next;
        let Some(dir) = self.dir else { return false };
        let moved = |e: &Event| {
            let below =
                matches!(e.kind, Kind::Create | Kind::Delete | Kind::Move);
            e.kind == Kind::Overflow || (below && e.rd == dir)
        };
        events.iter().any(moved)
    }

    /// The key after a `g`: `gg` is the first entry, and a `g` before
    /// anything else is nothing at all.
    fn after_g(&mut self, key: Key) {
        if key == Key::Char('g') {
            self.at = 0;
        }
    }

    /// One key at the `:` line: it is typed into, dropped, or run,
    /// which gives the line back. Backspace over an empty line drops
    /// it, as nvim has it.
    fn typed(&mut self, key: Key) -> Option<String> {
        let mut line = self.prompt.take()?;
        match key {
            Key::Char(c) => line.push(c),
            Key::Backspace if line.is_empty() => return None,
            Key::Backspace => {
                line.pop();
            }
            Key::Esc => return None,
            Key::Enter => return Some(line),
            _ => {}
        }
        self.prompt = Some(line);
        None
    }

    /// The entry below the selected one; the selection stops at the
    /// last, there being nothing under it.
    fn below(&self) -> usize {
        (self.at + 1).min(self.last())
    }

    /// The last entry there is, and the first for a listing of none.
    const fn last(&self) -> usize {
        self.entries.len().saturating_sub(1)
    }

    /// What to show: the cursor on the first byte of the selected
    /// line, the first line shown moved to keep it in the rows the
    /// region has, and the `:` line or the last message as the status.
    fn view(&mut self) -> window::View {
        let height = self.rows.max(1);
        if self.at < self.top {
            self.top = self.at;
        } else if self.at >= self.top + height {
            self.top = self.at + 1 - height;
        }
        window::View {
            over: self.buffer.unwrap_or(NONE),
            top: byte_at(&self.entries, self.top),
            cursor: byte_at(&self.entries, self.at),
            shape: BLOCK,
            spans: spans(&self.entries).collect(),
            status: self.status(),
        }
    }

    /// The status word: the `:` line as it was typed while one is
    /// open, else what the last key had to say.
    fn status(&self) -> String {
        let said = || self.message.clone();
        self.prompt.as_ref().map_or_else(said, |line| format!(":{line}"))
    }
}

/// The Container the region was opened on. A region over a cell or
/// over nothing is not the explorer's to show.
fn container(
    ctx: &dyn Calls,
    over: Rd,
) -> Result<reovim_kernel_interface::Info, Error> {
    if over == NONE {
        return Err(Error::Unsupported);
    }
    let info = ops::info(ctx, over)?;
    info.flags
        .contains(Flags::CONTAINER)
        .then_some(info)
        .ok_or(Error::Unsupported)
}

/// What the Container holds: `../` first where there is a parent, the
/// Containers below it, then the cells, each group by name as bytes,
/// which is the order `str` compares in.
fn listing(ctx: &dyn Calls, dir: Rd) -> Result<Vec<Entry>, Error> {
    let below = ops::children(ctx, dir)?
        .into_iter()
        .map(|rd| entry(ctx, rd))
        .collect::<Result<Vec<_>, _>>()?;
    ordered(ctx, dir, below)
}

fn ordered(
    ctx: &dyn Calls,
    dir: Rd,
    below: Vec<Entry>,
) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    if let Some(parent) = parent_of(ctx, dir)? {
        let name = String::from("..");
        entries.push(Entry { rd: parent, name, container: true, api: false });
    }
    let (mut dirs, mut cells): (Vec<Entry>, Vec<Entry>) =
        below.into_iter().partition(|entry| entry.container);
    dirs.sort_by(|a, b| a.name.cmp(&b.name));
    cells.sort_by(|a, b| a.name.cmp(&b.name));
    entries.append(&mut dirs);
    entries.append(&mut cells);
    Ok(entries)
}

/// One child as the listing has it.
fn entry(ctx: &dyn Calls, rd: Rd) -> Result<Entry, Error> {
    let info = ops::info(ctx, rd)?;
    let container = info.flags.contains(Flags::CONTAINER);
    let api = !info.apis.is_empty();
    Ok(Entry { rd, name: info.name.unwrap_or_default(), container, api })
}

/// Adjacent names of one style share a span across their separating LFs.
fn spans(entries: &[Entry]) -> impl Iterator<Item = window::Span> {
    let mut at = 0;
    entries.chunk_by(|a, b| a.style() == b.style()).filter_map(move |run| {
        let from = at;
        at += run.iter().map(|e| e.bytes() as u64 + 1).sum::<u64>();
        run[0].style().map(|style| window::Span { from, to: at - 1, style })
    })
}

/// The Container above `dir`, or nothing at the tree's root, which has
/// no parent to go to.
fn parent_of(ctx: &dyn Calls, dir: Rd) -> Result<Option<Rd>, Error> {
    match ops::parent(ctx, dir) {
        Err(Error::Invalid) => Ok(None),
        found => found.map(Some),
    }
}

/// The listing as the Buffer holds it: one entry per line.
fn shown(entries: &[Entry]) -> String {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&entry.line());
        text.push('\n');
    }
    text
}

/// The first byte of the line entry `n` is on.
fn byte_at(entries: &[Entry], n: usize) -> u64 {
    let bytes: usize = entries.iter().take(n).map(|e| e.bytes() + 1).sum();
    bytes as u64
}

/// Where the selection lands after a refill: on the name it was on
/// while that name is still there, else where it was, clamped to the
/// last entry.
fn kept(entries: &[Entry], was: Option<&str>, at: usize) -> usize {
    let same = |name: &str| entries.iter().position(|e| e.name == name);
    let clamped = || at.min(entries.len().saturating_sub(1));
    was.and_then(same).unwrap_or_else(clamped)
}
