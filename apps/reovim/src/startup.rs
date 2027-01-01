//! Bounded opt-in startup observations; export starts after the first flush.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::rc::Rc;

use reovim_client::{Host, SELF};
use reovim_host::clock;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Module, Rd, Reply, Rights, part,
};

const SPANS: usize = 128;
const DEPTH: usize = 16;
const LABEL: usize = 64;

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static CAPTURE: RefCell<Option<Box<Capture>>> =
        const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
struct Span {
    label: [u8; LABEL],
    len: usize,
    parent: usize,
    start: [u64; 2],
    end: Option<[u64; 2]>,
}

const EMPTY: Span =
    Span { label: [0; LABEL], len: 0, parent: 0, start: [0; 2], end: None };

struct Capture {
    spans: [Span; SPANS],
    used: usize,
    stack: [usize; DEPTH],
    depth: usize,
    status: &'static str,
    sealed: bool,
    observer: [u64; 2],
}

impl Capture {
    const fn new() -> Self {
        Self {
            spans: [EMPTY; SPANS],
            used: 0,
            stack: [0; DEPTH],
            depth: 0,
            status: "recording",
            sealed: false,
            observer: [0; 2],
        }
    }

    fn point(&mut self, name: &str, enter: bool, at: [u64; 2]) {
        if self.status != "recording" {
            return;
        }
        if name.is_empty()
            || name.len() > LABEL
            || !name.bytes().all(label_byte)
        {
            self.status = "label";
            return;
        }
        if enter {
            self.enter(name, at);
        } else {
            self.leave(name, at);
        }
    }

    fn enter(&mut self, name: &str, at: [u64; 2]) {
        if self.used == SPANS || self.depth == DEPTH {
            self.status = "capacity";
            return;
        }
        let mut span = EMPTY;
        span.label[..name.len()].copy_from_slice(name.as_bytes());
        span.len = name.len();
        span.parent =
            self.depth.checked_sub(1).map_or(0, |i| self.stack[i] + 1);
        span.start = at;
        self.spans[self.used] = span;
        self.stack[self.depth] = self.used;
        self.used += 1;
        self.depth += 1;
    }

    fn leave(&mut self, name: &str, at: [u64; 2]) {
        let Some(top) = self.depth.checked_sub(1) else {
            self.status = "nesting";
            return;
        };
        let span = &mut self.spans[self.stack[top]];
        if span.label[..span.len] != *name.as_bytes() {
            self.status = "nesting";
            return;
        }
        if at[0] < span.start[0] || at[1] < span.start[1] {
            self.status = "clock";
            return;
        }
        span.end = Some(at);
        self.depth = top;
    }

    fn render(&self) -> Result<String, Error> {
        if !self.sealed {
            return Err(Error::Busy);
        }
        let mut out = format!(
            "startup 1 {}\nobserver {} {}\nretained_bytes {}\n",
            self.status,
            self.observer[0],
            self.observer[1],
            core::mem::size_of::<Self>(),
        );
        for (index, span) in self.spans[..self.used].iter().enumerate() {
            row(&mut out, index + 1, span)?;
        }
        Ok(out)
    }
}

const fn label_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'/' | b'_' | b'-')
}

fn row(out: &mut String, id: usize, span: &Span) -> Result<(), Error> {
    let name = core::str::from_utf8(&span.label[..span.len])
        .map_err(|_| Error::Invalid)?;
    let end = span.end.map_or_else(
        || String::from("- -"),
        |end| format!("{} {}", end[0], end[1]),
    );
    writeln!(
        out,
        "span {id} {} {name} {} {} {end}",
        span.parent, span.start[0], span.start[1]
    )
    .map_err(|_| Error::NoSpace)
}

fn stamp() -> Option<[u64; 2]> {
    clock::monotonic_absolute()
        .ok()
        .zip(clock::thread_cpu().ok())
        .map(Into::into)
}

pub fn begin() -> Result<(), crate::Fail> {
    if std::env::var("REOVIM_STARTUP_TRACE").as_deref() != Ok("1") {
        return Ok(());
    }
    let before = stamp()
        .ok_or_else(|| crate::Fail::Cli("startup clock unavailable".into()))?;
    let mut capture = Box::new(Capture::new());
    capture.point("main", true, before);
    capture.point("observer.setup", true, before);
    let after = stamp()
        .ok_or_else(|| crate::Fail::Cli("startup clock unavailable".into()))?;
    capture.point("observer.setup", false, after);
    CAPTURE.with(|slot| *slot.borrow_mut() = Some(capture));
    ACTIVE.with(|active| active.set(true));
    Ok(())
}

pub fn observer() -> Option<fn(&str, bool)> {
    ACTIVE.with(|active| active.get().then_some(point as fn(&str, bool)))
}

pub fn during<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let Some(observe) = observer() else { return work() };
    observe(name, true);
    let result = work();
    observe(name, false);
    result
}

pub fn point(name: &str, enter: bool) {
    if observer().is_none() {
        return;
    }
    let before = stamp();
    CAPTURE.with(|slot| observe(slot, name, enter, before));
}

fn observe(
    slot: &RefCell<Option<Box<Capture>>>,
    name: &str,
    enter: bool,
    before: Option<[u64; 2]>,
) {
    let mut slot = slot.borrow_mut();
    let Some(capture) = slot.as_mut() else { return };
    let Some(before) = before else {
        capture.status = "clock";
        return;
    };
    capture.point(name, enter, before);
    let Some(after) = stamp() else {
        capture.status = "clock";
        return;
    };
    let Some(wall) = after[0].checked_sub(before[0]) else {
        capture.status = "clock";
        return;
    };
    let Some(cpu) = after[1].checked_sub(before[1]) else {
        capture.status = "clock";
        return;
    };
    capture.observer[0] = capture.observer[0].saturating_add(wall);
    capture.observer[1] = capture.observer[1].saturating_add(cpu);
}

pub fn module(name: &str, enter: bool) {
    point(name, enter);
}

pub fn named<T>(prefix: &str, name: &str, work: impl FnOnce() -> T) -> T {
    if observer().is_none() {
        return work();
    }
    if prefix.len() + name.len() > LABEL {
        CAPTURE.with(|slot| failed(slot, "label"));
        return work();
    }
    during(&format!("{prefix}{name}"), work)
}

fn failed(slot: &RefCell<Option<Box<Capture>>>, reason: &'static str) {
    if let Some(capture) = slot.borrow_mut().as_mut() {
        capture.status = reason;
    }
}

/// The first frame is out.
pub fn finish(host: &Host) {
    host.observe_startup(None);
    host.shown();
    if observer().is_none() {
        return;
    }
    point("main", false);
    ACTIVE.with(|active| active.set(false));
    CAPTURE.with(seal);
}

fn seal(slot: &RefCell<Option<Box<Capture>>>) {
    let mut slot = slot.borrow_mut();
    let Some(capture) = slot.as_mut() else { return };
    if capture.status == "recording" && capture.depth == 0 {
        capture.status = "complete";
    }
    capture.sealed = true;
}

pub fn install(host: &Host) -> Result<(), Error> {
    if observer().is_none() {
        return Ok(());
    }
    let service = Rc::new(Snapshot);
    host.load("startup-observer", service.clone(), vec![service])?;
    Ok(())
}

struct Snapshot;

impl Module for Snapshot {
    fn start(&self, ctx: &dyn Calls, _: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), SELF, Some("startup"))?;
        ctx.report(rd, Flags::READ, &[])
    }
}

impl Driver for Snapshot {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        CAPTURE.with(|slot| {
            slot.borrow()
                .as_ref()
                .ok_or(Error::Gone)
                .and_then(|capture| capture.render())
                .map(|bytes| part(bytes.as_bytes(), at, len))
                .into()
        })
    }
}

#[cfg(test)]
mod tests;
