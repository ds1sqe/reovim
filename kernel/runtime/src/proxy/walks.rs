//! What a Client's `lookup` or `children` named, made into mirror rows.
//!
//! Each round is a turn of the Client's own loop, so what is known to be
//! needed is asked for in one: the `Info` of every rd a listing named,
//! and, with a listing somebody asked for, those of the rows beside it,
//! which one who walks the tree asks for next.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;

use reovim_kernel_interface::{
    Calls, Decl, Error, Flags, Hash, Info, ModuleId, Op, Out, Outcome, Rd,
    Token,
};

use super::{Job, Proxy, State, Then, declarations, errored};
use crate::dispatch::mark;
use crate::kernel::Kernel;
use crate::table::Table;

/// Most ops one answer to a `Since` asks for. One walk has no more
/// `Info`s out than that, so nobody else's op waits for a long listing.
pub(super) const TURN: usize = 16;

/// What a caller asked for, which says how the rows answer it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Want {
    /// A `lookup`: the one row it found.
    One,
    /// A listing: every row, in the Client's order.
    All,
}

/// A forwarded `lookup` or `children` being turned into mirror rows.
pub(super) struct Walk {
    /// The mirrored parent every row is registered under.
    pub at: Rd,
    want: Want,
    /// The Client's rds that have no row yet, in its order.
    pub rest: VecDeque<Rd>,
    /// Those of them whose `Info` is still to be asked for.
    unasked: VecDeque<Rd>,
    /// What the Client said of them.
    infos: BTreeMap<Rd, Result<Info, Error>>,
    /// The declarations of theirs the Kernel did not know.
    decls: BTreeMap<Hash, Result<Decl, Error>>,
    /// Whether those are asked for, which is once every `Info` is here.
    typed: bool,
    /// How many answers the walk waits for.
    left: usize,
    /// The rows made, in the Client's order.
    made: Vec<Rd>,
}

impl Walk {
    /// The caller's answer, once nothing is left to shape.
    fn answer(&self) -> Outcome {
        match self.want {
            Want::One => {
                self.made.first().copied().map(Out::Rd).ok_or(Error::Invalid)
            }
            Want::All => Ok(Out::Rds(self.made.clone())),
        }
    }

    /// The declarations of what `rd` offers.
    fn apis(&self, kernel: &Kernel, info: &Info) -> Result<Vec<Decl>, Error> {
        let known = |hash: &Hash| {
            let known = kernel.state.borrow().decls.get(hash).cloned();
            known.map_or_else(
                || self.decls.get(hash).cloned().unwrap_or(Err(Error::Gone)),
                Ok,
            )
        };
        info.apis.iter().map(known).collect()
    }
}

impl State {
    /// Ops made or sent and not answered that a caller waits on: what
    /// [`super::QUEUE`] bounds. A walk is one, however much it asks for,
    /// and a listing nobody wanted yet is none.
    pub(super) fn held(&self) -> usize {
        let own = |then: &&Then| match then {
            Then::Shape { .. } => true,
            Then::Declaration(loading) => declarations::shared(loading),
            _ => false,
        };
        let queued = self.queue.iter().map(|job| &job.then);
        let all = queued.chain(self.waiting.values());
        (all.filter(|then| !own(then)).count() + self.walks.len())
            .saturating_sub(self.ahead.len())
    }

    /// Whether `job` is of a listing nobody has asked for.
    fn early(&self, job: &Job) -> bool {
        let of = match job.then {
            Then::Shape { walk, .. } => walk,
            _ => job.token,
        };
        self.ahead.values().any(|token| *token == of)
    }

    /// Queue the listing of `rd`, which nobody has asked for.
    fn read_ahead(&mut self, rd: Rd) {
        let token = self.token();
        self.ahead.insert(rd, token);
        let then = Then::Found { at: rd, want: Want::All };
        self.queue.push_back(Job { token, op: Op::Children { rd }, then });
    }

    /// The declarations the walk on `token` waits for from here on, less
    /// those that were asked for by another.
    fn wanted(&mut self, kernel: &Kernel, token: Token) -> Vec<Hash> {
        let mut asked = Vec::new();
        let Self { walks, loads, .. } = self;
        let Some(walk) = walks.get_mut(&token) else { return asked };
        if core::mem::replace(&mut walk.typed, true) {
            return asked;
        }
        let unknown = unknown(kernel, walk);
        walk.left = unknown.len();
        for hash in unknown {
            let waiting = loads.entry(hash).or_default();
            waiting.push(token);
            asked.extend((waiting.len() == 1).then_some(hash));
        }
        asked
    }

    /// The next `Info` the walk on `token` wants, queued with the walk.
    fn ask_next(&mut self, token: Token) {
        let Some(walk) = self.walks.get_mut(&token) else { return };
        let Some(rd) = walk.unasked.pop_front() else { return };
        let own = self.token();
        let then = Then::Shape { walk: token, rd };
        let job = Job { token: own, op: Op::Info { rd }, then };
        if self.early(&job) {
            self.queue.push_back(job);
        } else {
            self.put(job);
        }
    }

    /// Queue a job somebody waits for: behind all of those, and before
    /// what is read ahead, which is at the queue's end.
    pub(super) fn put(&mut self, job: Job) {
        let last = self.queue.iter().rposition(|job| !self.early(job));
        self.queue.insert(last.map_or(0, |at| at + 1), job);
    }

    /// A caller asks for the listing of `row` that is on its way: the
    /// token to wait on, what is queued for it no longer behind others'.
    pub(super) fn taken(&mut self, row: Rd) -> Option<Token> {
        let token = self.ahead.remove(&row)?;
        let queue = core::mem::take(&mut self.queue);
        let (early, asked): (VecDeque<_>, _) =
            queue.into_iter().partition(|job| self.early(job));
        self.queue = asked;
        self.queue.extend(early);
        Some(token)
    }

    /// Whether the listing of `row` was made at the Client and its rows
    /// are not all here.
    fn shaping(&self, row: Rd) -> bool {
        let lists = |walk: &Walk| walk.at == row && walk.want == Want::All;
        self.walks.values().any(lists)
    }

    /// A name came under `row`: a listing that was made before it is not
    /// what the next caller is answered from.
    pub(super) fn came(&mut self, row: Rd) {
        if self.shaping(row) {
            self.moved.insert(row);
        }
    }
}

impl Proxy {
    /// With the listing of `at` that a caller asked for, those of the
    /// Containers beside it which nobody has listed.
    pub(super) fn look_ahead(&self, kernel: &Kernel, token: Token, at: Rd) {
        let kernel = kernel.state.borrow();
        let table = &kernel.table;
        let mut s = self.state.borrow_mut();
        if s.ahead.get(&at) == Some(&token) {
            return;
        }
        let Ok(Some(parent)) = table.get(at).map(|entry| entry.parent) else {
            return;
        };
        let Ok(beside) = table.get(parent) else { return };
        if !beside.listed || !s.to_client.contains_key(&parent) {
            return;
        }
        let room = (TURN - 1).saturating_sub(s.ahead.len());
        let wanted = |rd: &Rd| {
            *rd != at && unlisted(table, *rd) && !s.ahead.contains_key(rd)
        };
        let rows = beside.children.iter().copied().filter(wanted);
        let rows: Vec<Rd> = rows.take(room).collect();
        for rd in rows {
            s.read_ahead(rd);
        }
    }

    /// The rds the Client answered a `lookup` or a `children` with: the
    /// `Info` of each that has no row is asked for.
    pub(super) fn found(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        (at, want): (Rd, Want),
        outcome: Outcome,
    ) -> Result<(), Error> {
        let rest = match outcome {
            Ok(Out::Rd(rd)) => VecDeque::from([rd]),
            Ok(Out::Rds(rds)) => rds.into(),
            // A name that went, or one that never was: what the Client
            // says is what the caller hears.
            other => return self.walked(kernel, id, token, at, other),
        };
        if rest.contains(&Rd::NONE) {
            let refused = Err(Error::Invalid);
            return self.walked(kernel, id, token, at, refused);
        }
        let mut s = self.state.borrow_mut();
        let new = |rd: &&Rd| !s.to_server.contains_key(*rd);
        let unasked: VecDeque<_> = rest.iter().filter(new).copied().collect();
        let walk = Walk {
            at,
            want,
            rest,
            left: unasked.len(),
            unasked,
            infos: BTreeMap::new(),
            decls: BTreeMap::new(),
            typed: false,
            made: Vec::new(),
        };
        s.walks.insert(token, walk);
        for _ in 0..TURN {
            s.ask_next(token);
        }
        drop(s);
        self.on(kernel, id, token)
    }

    /// The name and flags of one rd a walk named; with the last of them
    /// the rows are made.
    pub(super) fn shaped(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        rd: Rd,
        outcome: Outcome,
    ) -> Result<(), Error> {
        let now = kernel.now();
        kernel.state.borrow_mut().pending.heard(id, token.0, now);
        let info = match outcome {
            Ok(Out::Info(info)) => Ok(info),
            // The name went between the listing and the asking.
            other => Err(errored(&other)),
        };
        let mut s = self.state.borrow_mut();
        let walk = s.walks.get_mut(&token).ok_or(Error::Invalid)?;
        walk.infos.insert(rd, info);
        walk.left -= 1;
        s.ask_next(token);
        drop(s);
        self.on(kernel, id, token)
    }

    /// The Client goes on with a declaration, for each walk that waits.
    pub(super) fn heard(&self, kernel: &Kernel, id: ModuleId, hash: Hash) {
        let now = kernel.now();
        let mut kernel = kernel.state.borrow_mut();
        for token in self.state.borrow().loads.get(&hash).into_iter().flatten()
        {
            kernel.pending.heard(id, token.0, now);
        }
    }

    /// A declaration is here, or refused, for each walk that waits.
    pub(super) fn declared(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        hash: Hash,
        result: &Result<Decl, Error>,
    ) {
        let tokens = self.state.borrow_mut().loads.remove(&hash);
        for token in tokens.unwrap_or_default() {
            // A caller that has left is told nothing, and the others are.
            let _ = self.handed(kernel, id, token, hash, result.clone());
        }
    }

    fn handed(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        hash: Hash,
        result: Result<Decl, Error>,
    ) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        let walk = s.walks.get_mut(&token).ok_or(Error::Invalid)?;
        walk.decls.insert(hash, result);
        walk.left -= 1;
        drop(s);
        self.on(kernel, id, token)
    }

    /// On with a walk that waits for nothing: the declarations of what
    /// it found, each asked for once whoever wants it, and then the rows.
    fn on(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
    ) -> Result<(), Error> {
        let waits = |s: &State| s.walks.get(&token).map(|walk| walk.left);
        if waits(&self.state.borrow()) != Some(0) {
            return Ok(());
        }
        let wanted = self.state.borrow_mut().wanted(kernel, token);
        for hash in wanted {
            declarations::load(self, hash);
        }
        if waits(&self.state.borrow()) != Some(0) {
            return Ok(());
        }
        let walk = self.state.borrow_mut().walks.remove(&token);
        let Some(mut walk) = walk else { return Ok(()) };
        let made = self.rows(kernel, id, &mut walk);
        let outcome = made.and_then(|()| walk.answer());
        self.walked(kernel, id, token, walk.at, outcome)
    }

    /// A row for each rd of the walk, in the Client's order.
    fn rows(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        walk: &mut Walk,
    ) -> Result<(), Error> {
        while let Some(rd) = walk.rest.pop_front() {
            let row = self.row(kernel, id, walk, rd)?;
            walk.made.push(row);
        }
        Ok(())
    }

    fn row(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        walk: &Walk,
        rd: Rd,
    ) -> Result<Rd, Error> {
        let known = self.state.borrow().to_server.get(&rd).copied();
        if let Some(row) = known {
            return Ok(row);
        }
        // One with neither had a row when the walk began.
        let info = walk.infos.get(&rd).ok_or(Error::Gone)?;
        let info = info.as_ref().map_err(|error| *error)?;
        let apis = walk.apis(kernel, info)?;
        declarations::row(self, kernel, id, (rd, walk.at), info, &apis)
    }

    /// The end of a walk under `at`: the caller's answer, or, where
    /// nobody has asked yet, the listing the next one is answered from.
    pub(super) fn walked(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        at: Rd,
        outcome: Outcome,
    ) -> Result<(), Error> {
        let mut s = self.state.borrow_mut();
        let unasked = s.ahead.get(&at) == Some(&token);
        if unasked {
            s.ahead.remove(&at);
        }
        drop(s);
        let told = if unasked {
            mark(kernel, at, outcome.is_ok());
            Ok(())
        } else {
            kernel.calls(id).done(token, outcome)
        };
        let mut s = self.state.borrow_mut();
        if s.moved.contains(&at) {
            mark(kernel, at, false);
        }
        if !s.shaping(at) {
            s.moved.remove(&at);
        }
        told
    }
}

/// Whether `rd` is a Container the Kernel has no listing of.
fn unlisted(table: &Table, rd: Rd) -> bool {
    table.get(rd).is_ok_and(|entry| {
        !entry.listed && entry.flags.contains(Flags::CONTAINER)
    })
}

/// The declarations the walk's rds offer and the Kernel does not know.
fn unknown(kernel: &Kernel, walk: &Walk) -> BTreeSet<Hash> {
    let known = &kernel.state.borrow().decls;
    let infos = walk.infos.values().flatten();
    let hashes = infos.flat_map(|info| info.apis.iter().copied());
    hashes.filter(|hash| !known.contains_key(hash)).collect()
}
