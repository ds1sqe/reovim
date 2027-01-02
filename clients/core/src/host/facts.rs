//! What the server said last of the names in its tree, for a turn that
//! may not wait for it.

use super::{
    Answer, BTreeMap, Completion, Error, Host, ModuleId, Op, Out, ROOT, Rd,
    Reply, RequestId, Rights, String, Vec, local, refused,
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
    /// Each with the age it was learned in.
    known: BTreeMap<About, (Out, u64)>,
    asked: Vec<(RequestId, About)>,
    /// While a start asks for each name once: the link it does so on.
    once: Option<u64>,
    /// While a command runs: the link it does so on.
    command: Option<u64>,
    /// Goes up with each command and each change. What a command learned
    /// in an earlier age it asks for again.
    age: u64,
    /// Answers to what was asked together, until each is taken.
    ahead: Vec<(Op, Answer)>,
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
        self.known.insert(about, (out.clone(), self.age));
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
        self.wire.borrow_mut().close_now();
    }

    /// Whether an editor starts on a link that is whole. What it has not to
    /// know before the first frame does not wait for an answer.
    pub(super) fn starts(&self) -> bool {
        let breaks = self.wire.borrow().breaks();
        self.facts.borrow().once == Some(breaks)
    }

    fn kept(&self, about: &About) -> Option<Out> {
        let facts = self.facts.borrow();
        let (out, age) = facts.known.get(about)?;
        let breaks = self.wire.borrow().breaks();
        let kept = facts.once == Some(breaks)
            || facts.command == Some(breaks) && *age == facts.age;
        kept.then(|| out.clone())
    }

    /// A command asks once for each name, until something changes: it
    /// walks the same paths for each who wants them.
    pub(super) fn command_asks_once(&self, on: bool) {
        let breaks = self.wire.borrow().breaks();
        self.facts.borrow_mut().command = on.then_some(breaks);
        self.changed();
    }

    /// Something at the server is not what it was.
    pub(super) fn changed(&self) {
        self.facts.borrow_mut().age += 1;
    }

    /// The end of a request by which a draft may have changed something.
    pub(super) fn change_ended(&self, id: RequestId) -> Option<Completion> {
        let receipt = self.wire.borrow_mut().take_completion(id)?;
        self.changed();
        Some(receipt)
    }

    /// The reply to each of `ops`: those for the server go out together, and
    /// each is then done as if it were alone, with its answer there already.
    /// A turn that may not wait for the server asks for one after the other.
    pub(super) fn together(
        &self,
        module: ModuleId,
        ops: Vec<Op>,
    ) -> Vec<Reply<Out>> {
        let waits = !self.in_frame() && !self.waits_bounded();
        let asks = ops.iter().filter(|op| waits && self.goes_out(op));
        let asks: Vec<_> = asks.cloned().collect();
        if asks.len() > 1 {
            let answers = self.wire.borrow_mut().requests(asks.clone());
            let answers =
                answers.into_iter().map(|out| out.map_err(|f| refused(&f)));
            self.facts.borrow_mut().ahead =
                asks.into_iter().zip(answers).collect();
        }
        let replies =
            ops.into_iter().map(|op| self.submitted(module, op)).collect();
        // Of two equal questions the second may have known its answer. What
        // is left must not answer a later one.
        self.facts.borrow_mut().ahead.clear();
        replies
    }

    /// Whether `op` goes to the server as it is, with the next answer.
    fn goes_out(&self, op: &Op) -> bool {
        let known = || About::of(op).is_some_and(|a| self.kept(&a).is_some());
        match op {
            Op::Info { rd } | Op::Parent { rd } => !local(rd.0) && !known(),
            Op::Read { h, .. } => !local(h.0),
            // The log and what stands at home open otherwise.
            Op::Open { rd, rights } => {
                !local(rd.0)
                    && self.home(*rd) == *rd
                    && *rights != Rights::WRITE
            }
            Op::Call { h, api, method, .. } => {
                !local(h.0) && !self.composition_call(*api, *method)
            }
            _ => false,
        }
    }

    /// The answer to `op` where it was asked for together with others.
    pub(super) fn ahead(&self, op: &Op) -> Option<Answer> {
        let ahead = &mut self.facts.borrow_mut().ahead;
        let at = ahead.iter().position(|(asked, _)| asked == op)?;
        Some(ahead.remove(at).1)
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
        if let Some((out, _)) = self.facts.borrow().known.get(&about) {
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
        let answer = receipt.result.map_err(|fault| refused(&fault));
        facts.learned(about, &answer);
    }
}

/// The server's `/sys/decls`, walked to once and kept. It is asked for
/// only when a lookup names a hash this Host published, so no other
/// local op pays a wire message for it; a reader that walked there
/// itself has left the way in [`Fixed`] already.
pub(super) fn decls_rd(host: &Host) -> Option<Rd> {
    if let Some(rd) = host.state.borrow().fixed.decls {
        return Some(rd);
    }
    let sys = found(host.sent(Op::Lookup { rd: ROOT, name: "sys".into() }))?;
    let rd = found(host.sent(Op::Lookup { rd: sys, name: "decls".into() }))?;
    let fixed = &mut host.state.borrow_mut().fixed;
    (fixed.sys, fixed.decls) = (Some(sys), Some(rd));
    Some(rd)
}

/// The rd a finished `Lookup` answered.
fn found(answer: Answer) -> Option<Rd> {
    match answer.ok()? {
        Out::Rd(rd) => Some(rd),
        _ => None,
    }
}
