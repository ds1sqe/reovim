//! One peer operation per step; Pending belongs to the next terminal turn.

use std::collections::BTreeMap;

use reovim_client::{Client, Fault, RequestId};
use reovim_client_api::display;
use reovim_kernel_interface::{
    Error, Event, Handle, Kind, Op, Out, Rd, Rights,
};
use reovim_sdk::{decode, walk};

// A Screen can span several wire frames; the declaration-fit test guards this.
const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Part {
    Text,
    Cols,
}

#[derive(Clone, Copy)]
enum Stage {
    Resolve(Part),
    OpenWatch,
    Watch,
    Baseline,
    Open(Part),
    Read(Part),
    Events,
}

pub(super) struct Reader {
    target: String,
    known: BTreeMap<(Rd, String), Rd>,
    stage: Stage,
    request: Option<RequestId>,
    original: Option<Op>,
    text: Rd,
    cols: Rd,
    watch: Option<Handle>,
    opened: Option<Handle>,
    bytes: Vec<u8>,
    cursor: u64,
    screen: Option<display::Screen>,
    next_screen: Option<display::Screen>,
    width: u64,
    ended: bool,
}

impl Reader {
    pub(super) fn new(target: &str) -> Self {
        Self {
            target: target.trim_end_matches('/').into(),
            known: BTreeMap::new(),
            stage: Stage::Resolve(Part::Text),
            request: None,
            original: None,
            text: walk::ROOT,
            cols: walk::ROOT,
            watch: None,
            opened: None,
            bytes: Vec::new(),
            cursor: 0,
            screen: None,
            next_screen: None,
            width: 0,
            ended: false,
        }
    }

    pub(super) fn screen(&self) -> Option<(&display::Screen, u64)> {
        self.screen.as_ref().map(|screen| (screen, self.width))
    }

    pub(super) const fn ended(&self) -> bool {
        self.ended
    }

    pub(super) const fn waiting(&self) -> bool {
        self.request.is_some() || matches!(self.stage, Stage::Events)
    }

    pub(super) fn step(&mut self, client: &mut Client) -> Result<bool, Fault> {
        if let Some(id) = self.request {
            return self.collect(client, id);
        }
        let op = self.next();
        match client.submit_owned(op.clone()) {
            Ok(id) => {
                self.original = Some(op);
                self.request = Some(id);
            }
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => return Err(fault),
        }
        Ok(false)
    }

    fn collect(
        &mut self,
        client: &mut Client,
        id: RequestId,
    ) -> Result<bool, Fault> {
        let Some(receipt) = client.take_completion(id) else {
            return Ok(false);
        };
        self.request = None;
        let result = match receipt.result {
            Ok(out) => Ok(out),
            Err(Fault::Kernel(error)) => Err(error),
            Err(fault) => return Err(fault),
        };
        self.ready(result)
    }

    fn ready(&mut self, result: Result<Out, Error>) -> Result<bool, Fault> {
        self.request = None;
        match result {
            Ok(out) => return self.received(out),
            Err(Error::Gone | Error::Cancelled) if self.watch.is_some() => {
                self.ended = true;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(false)
    }

    fn resolve(&self, part: Part) -> Result<Rd, Op> {
        let tail = match part {
            Part::Text => "text",
            Part::Cols => "info/cols",
        };
        let path = format!("{}/{tail}", self.target);
        walk::walk(walk::ROOT, &path, |step| self.known(step))
    }

    fn known(&self, step: walk::Step<'_>) -> Result<Rd, Op> {
        let (rd, name, op) = match step {
            walk::Step::Child { rd, name } => {
                (rd, name, Op::Lookup { rd, name: name.into() })
            }
            walk::Step::Parent { rd } => (rd, "..", Op::Parent { rd }),
        };
        self.known.get(&(rd, name.into())).copied().ok_or(op)
    }

    fn next(&mut self) -> Op {
        match self.stage {
            Stage::Resolve(part) => self.lookup(part),
            Stage::OpenWatch => {
                Op::Open { rd: self.text, rights: Rights::READ }
            }
            Stage::Watch => {
                Op::Watch { h: self.watch.expect("opened watch"), on: true }
            }
            Stage::Baseline | Stage::Events => {
                Op::Since { cursor: self.cursor }
            }
            Stage::Open(part) => self.snapshot(part),
            Stage::Read(part) => self.reading(part),
        }
    }

    fn snapshot(&mut self, part: Part) -> Op {
        if self.handle(part).is_none() {
            return Op::Open { rd: self.rd(part), rights: Rights::READ };
        }
        self.bytes.clear();
        self.stage = Stage::Read(part);
        self.reading(part)
    }

    const fn handle(&self, part: Part) -> Option<Handle> {
        match part {
            Part::Text => self.watch,
            Part::Cols => self.opened,
        }
    }

    fn reading(&self, part: Part) -> Op {
        Op::Read {
            h: self.handle(part).expect("retained snapshot"),
            at: u64::try_from(self.bytes.len()).expect("bounded snapshot"),
            len: 64 * 1024,
        }
    }

    const fn rd(&self, part: Part) -> Rd {
        match part {
            Part::Text => self.text,
            Part::Cols => self.cols,
        }
    }

    fn lookup(&mut self, part: Part) -> Op {
        match self.resolve(part) {
            Err(op) => op,
            Ok(rd) => {
                self.resolved(part, rd);
                self.next()
            }
        }
    }

    const fn resolved(&mut self, part: Part, rd: Rd) {
        self.stage = match part {
            Part::Text => {
                self.text = rd;
                Stage::Resolve(Part::Cols)
            }
            Part::Cols => {
                self.cols = rd;
                Stage::OpenWatch
            }
        };
    }

    fn received(&mut self, out: Out) -> Result<bool, Fault> {
        match (self.stage, out) {
            (Stage::Resolve(_), Out::Rd(next)) => {
                let key = match self.original.take().expect("lookup sent") {
                    Op::Lookup { rd, name } => (rd, name),
                    Op::Parent { rd } => (rd, "..".into()),
                    _ => return Err(Fault::Wire),
                };
                self.known.insert(key, next);
            }
            (Stage::OpenWatch, Out::Handle(h)) => {
                self.watch = Some(h);
                self.stage = Stage::Watch;
            }
            (Stage::Watch, Out::Unit) => self.stage = Stage::Baseline,
            (Stage::Baseline, Out::Events { cursor, .. }) => {
                self.cursor = cursor;
                self.stage = Stage::Open(Part::Text);
            }
            (Stage::Open(part), Out::Handle(h)) => {
                self.opened = Some(h);
                self.bytes.clear();
                self.stage = Stage::Read(part);
            }
            (Stage::Read(part), Out::Bytes(bytes)) => {
                return self.chunk(part, &bytes);
            }
            (Stage::Events, Out::Events { events, cursor, .. }) => {
                self.cursor = cursor;
                self.events(&events);
            }
            _ => return Err(Fault::Wire),
        }
        Ok(false)
    }

    fn chunk(&mut self, part: Part, bytes: &[u8]) -> Result<bool, Fault> {
        if bytes.is_empty() {
            return self.completed(part);
        }
        if bytes.len() > MAX_SNAPSHOT_BYTES.saturating_sub(self.bytes.len()) {
            return Err(Error::NoSpace.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(false)
    }

    fn events(&mut self, events: &[Event]) {
        self.ended = events
            .iter()
            .any(|event| event.kind == Kind::Gone && event.rd == self.text);
        if events.iter().any(|event| {
            event.kind == Kind::Overflow
                || event.kind == Kind::Modify && event.rd == self.text
        }) {
            self.stage = Stage::Open(Part::Text);
        }
    }

    fn completed(&mut self, part: Part) -> Result<bool, Fault> {
        match part {
            Part::Text => {
                self.next_screen = Some(decode(&self.bytes)?);
                self.stage = Stage::Open(Part::Cols);
                Ok(false)
            }
            Part::Cols => {
                self.width = std::str::from_utf8(&self.bytes)
                    .map_err(|_| Error::Invalid)?
                    .trim()
                    .parse()
                    .map_err(|_| Error::Invalid)?;
                self.screen = self.next_screen.take();
                self.stage = Stage::Events;
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
#[path = "reader_tests.rs"]
mod tests;
