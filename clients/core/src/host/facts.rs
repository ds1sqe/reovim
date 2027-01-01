//! What the server said last of the names in its tree, for a turn that
//! may not wait for it.

use super::{
    Answer, BTreeMap, Error, Host, Op, Out, ROOT, Rd, RequestId, String, Vec,
};

/// Answers kept. They are dropped together past this many.
const KEPT: usize = 4096;

/// Questions on their way at one time, of the link's sixteen requests.
const ASKED: usize = 4;

/// The rds on the way to the server's `/sys/decls`, remembered as a
/// lookup walks to them. Both are fixed rows of the Kernel's table, so
/// what was found once stays found: the walk the sdk makes to read a
/// declaration costs one pair of messages per Client and no more, and
/// a run of a local Driver after that reaches the link for nothing.
#[derive(Clone, Copy, Default)]
pub(super) struct Fixed {
    pub(super) sys: Option<Rd>,
    pub(super) decls: Option<Rd>,
    pub(super) log: Option<Rd>,
}

impl Fixed {
    /// The rd of `name` under `rd`, when it is one of the two steps and
    /// the walk has been made already.
    pub(super) fn known(self, rd: Rd, name: &str) -> Option<Rd> {
        match name {
            "sys" if rd == ROOT => self.sys,
            "decls" if Some(rd) == self.sys => self.decls,
            "log" if Some(rd) == self.sys => self.log,
            _ => None,
        }
    }

    /// One answered step remembered; every other lookup passes.
    pub(super) fn saw(&mut self, rd: Rd, name: &str, found: Rd) {
        match name {
            "sys" if rd == ROOT => self.sys = Some(found),
            "decls" if Some(rd) == self.sys => self.decls = Some(found),
            "log" if Some(rd) == self.sys => self.log = Some(found),
            _ => {}
        }
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum About {
    Child(Rd, String),
    Info(Rd),
    Parent(Rd),
}

impl About {
    fn of(op: &Op) -> Option<Self> {
        match op {
            Op::Lookup { rd, name } => Some(Self::Child(*rd, name.clone())),
            Op::Info { rd } => Some(Self::Info(*rd)),
            Op::Parent { rd } => Some(Self::Parent(*rd)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Facts {
    known: BTreeMap<About, Out>,
    asked: Vec<(RequestId, About)>,
    /// While a start asks for each name once: the link it does so on.
    once: Option<u64>,
}

impl Facts {
    fn learned(&mut self, about: About, answer: &Answer) {
        let Ok(out) = answer else {
            self.known.remove(&about);
            return;
        };
        if self.known.len() >= KEPT {
            self.known.clear();
        }
        self.known.insert(about, out.clone());
    }
}

impl Host {
    /// Ask the server once for each name from here to [`Host::shown`], or
    /// until the link breaks. A start walks the same path for each who
    /// wants it, and over a slow link each step is a wait. A name that was
    /// not there is asked for again.
    ///
    /// ```no_run
    /// # fn start(host: &reovim_client::Host) {
    /// host.ask_once();
    /// host.shown();
    /// # }
    /// ```
    pub fn ask_once(&self) {
        let breaks = self.wire.borrow().breaks();
        let mut facts = self.facts.borrow_mut();
        facts.known.clear();
        facts.once = Some(breaks);
    }

    /// The first frame is out: every name is asked for again.
    ///
    /// ```no_run
    /// # fn drawn(host: &reovim_client::Host) {
    /// host.shown();
    /// # }
    /// ```
    pub fn shown(&self) {
        self.facts.borrow_mut().once = None;
    }

    fn kept(&self, about: &About) -> Option<Out> {
        let facts = self.facts.borrow();
        let breaks = self.wire.borrow().breaks();
        (facts.once == Some(breaks)).then(|| facts.known.get(about).cloned())?
    }

    /// A question about a name in the server's tree. Where the answer
    /// would have to be waited for, it is the last one given, and `Busy`
    /// where there was none: that one is asked for in the background.
    pub(super) fn named(&self, op: Op) -> Answer {
        let Some(about) = About::of(&op) else { return self.sent(op) };
        if let Some(out) = self.kept(&about) {
            return Ok(out);
        }
        let framed = self.in_frame();
        let answer =
            if framed { Err(Error::Busy) } else { self.sent(op.clone()) };
        // Without the bound a `Busy` is the server's own, as for a Client that
        // gives no answer, and an ask on its way would refuse the next one.
        if answer != Err(Error::Busy) || !framed && !self.waits_bounded() {
            self.facts.borrow_mut().learned(about, &answer);
            return answer;
        }
        if let Some(out) = self.facts.borrow().known.get(&about) {
            return Ok(out.clone());
        }
        self.ask_about(op, about);
        Err(Error::Busy)
    }

    fn ask_about(&self, op: Op, about: About) {
        let mut facts = self.facts.borrow_mut();
        if facts.asked.len() == ASKED
            || facts.asked.iter().any(|(_, asked)| *asked == about)
        {
            return;
        }
        if let Ok(id) = self.wire.borrow_mut().submit_owned(op) {
            facts.asked.push((id, about));
        }
    }

    pub(super) fn poll_facts(&self) {
        let mut facts = self.facts.borrow_mut();
        let Some(&(id, _)) = facts.asked.first() else { return };
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        let (_, about) = facts.asked.remove(0);
        let answer = receipt.result.map_err(|fault| super::refused(&fault));
        facts.learned(about, &answer);
    }
}
