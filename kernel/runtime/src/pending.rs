//! Token to outcome. A Driver's own token value is scoped by its Module;
//! the caller sees a Kernel token. A token is the caller's that made
//! it: no other may ask its answer out or cancel it.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use reovim_kernel_interface::{
    Caller, Decl, Error, Handle, Hash, ModuleId, Out, Outcome, Rd, Reply,
    Token, check_reply,
};

pub enum State {
    Waiting,
    Done(Outcome),
    Cancelled,
}

pub struct Wait {
    /// The caller owed the answer: the one that ran the op. Its `Ask`
    /// collects the outcome and its `Cancel` drops the wait; any other
    /// caller naming this token is `Denied`.
    pub caller: Caller,
    /// The handle the wait is counted against, and for an `open` the
    /// handle the caller will be given; `None` for `lookup` and
    /// `children`, which name none.
    pub handle: Option<Handle>,
    /// This wait is the `open` that made `handle`: its `done` carries
    /// the Driver's cookie where every other carries the answer.
    pub opening: bool,
    /// The Container this wait is the listing of: its `done` is what
    /// fills that rd's cache, so the rd counts as listed when the rows
    /// land and not when the op was run.
    pub listing: Option<Rd>,
    /// The declaration and method whose output a call must answer.
    pub call: Option<(Hash, u16)>,
    /// When its Client was last heard on it, or the op was run, for a
    /// read that does not wait for ever.
    since: Option<u64>,
    /// The Client such a read waits for.
    client: Option<ModuleId>,
    pub state: State,
}

impl Wait {
    /// A wait that fills nothing of the Kernel's own in, which is what
    /// every op but an `open` and a `children` makes.
    const fn new(caller: Caller, handle: Option<Handle>) -> Self {
        Self {
            caller,
            handle,
            opening: false,
            listing: None,
            call: None,
            since: None,
            client: None,
            state: State::Waiting,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Opening {
    pub handle: Handle,
    pub driver: usize,
    pub context: crate::execution::Context,
}

pub struct Pending {
    by_token: BTreeMap<Token, Wait>,
    by_driver: BTreeMap<(ModuleId, u64), Producer>,
    next: u64,
    /// Clients that let a limit pass and were not heard since: who asks
    /// one of them now does not wait the limit out again.
    silent: BTreeSet<ModuleId>,
}

#[derive(Clone, Copy)]
struct Producer {
    token: Token,
    opening: Option<Opening>,
}

impl Pending {
    pub const fn new() -> Self {
        Self {
            by_token: BTreeMap::new(),
            by_driver: BTreeMap::new(),
            next: 1,
            silent: BTreeSet::new(),
        }
    }

    /// A slot answered `Pending(own)`; `Invalid` if `own` is outstanding.
    pub fn open(
        &mut self,
        module: ModuleId,
        own: u64,
        caller: Caller,
        handle: Option<Handle>,
    ) -> Result<Token, Error> {
        self.begin(module, own, Wait::new(caller, handle), None)
    }

    /// Remember the output contract on a call's newly opened wait.
    pub fn calling(
        &mut self,
        token: Token,
        api: Hash,
        method: u16,
    ) -> Result<(), Error> {
        self.by_token.get_mut(&token).ok_or(Error::Invalid)?.call =
            Some((api, method));
        Ok(())
    }

    /// This wait on the Client `module` began at `now` and has a limit,
    /// which a silent Client has let pass already.
    pub fn limit(&mut self, module: ModuleId, token: Token, now: u64) {
        let since = if self.silent.contains(&module) { 0 } else { now };
        if let Some(wait) = self.by_token.get_mut(&token) {
            wait.since = Some(since);
            wait.client = Some(module);
        }
    }

    /// The Client asks what there is to do, so it runs.
    pub fn awake(&mut self, module: ModuleId) {
        self.silent.remove(&module);
    }

    /// The Client answered one of the ops behind this wait, which goes on
    /// with the next: the limit is of a Client that is silent.
    pub fn heard(&mut self, module: ModuleId, own: u64, now: u64) {
        let Some(producer) = self.by_driver.get(&(module, own)) else { return };
        if let Some(wait) = self.by_token.get_mut(&producer.token) {
            wait.since = wait.since.map(|_| now);
        }
    }

    /// The caller's wait taken out when it was silent too `late`. Its
    /// producer stays, to close a cookie that arrives after all.
    pub fn overdue(
        &mut self,
        caller: Caller,
        token: Token,
        late: impl FnOnce(u64) -> bool,
    ) -> Option<Wait> {
        let wait = self.by_token.get(&token)?;
        let over = wait.caller == caller
            && matches!(wait.state, State::Waiting)
            && wait.since.is_some_and(late);
        if !over {
            return None;
        }
        let wait = self.by_token.remove(&token)?;
        self.silent.extend(wait.client);
        Some(wait)
    }

    /// The same for the `open` that made `handle`, whose `done` the
    /// Kernel reads as a cookie.
    pub fn opening(
        &mut self,
        module: ModuleId,
        own: u64,
        caller: Caller,
        opening: Opening,
    ) -> Result<Token, Error> {
        let mut wait = Wait::new(caller, Some(opening.handle));
        wait.opening = true;
        self.begin(module, own, wait, Some(opening))
    }

    /// The same for the `children` of `rd`, whose `done` is the
    /// listing that rd's cache then answers from.
    pub fn listing(
        &mut self,
        module: ModuleId,
        own: u64,
        caller: Caller,
        rd: Rd,
    ) -> Result<Token, Error> {
        let mut wait = Wait::new(caller, None);
        wait.listing = Some(rd);
        self.begin(module, own, wait, None)
    }

    fn begin(
        &mut self,
        module: ModuleId,
        own: u64,
        wait: Wait,
        opening: Option<Opening>,
    ) -> Result<Token, Error> {
        if self.by_driver.contains_key(&(module, own)) {
            return Err(Error::Invalid);
        }
        let token = Token(self.next);
        self.next += 1;
        self.by_driver.insert((module, own), Producer { token, opening });
        self.by_token.insert(token, wait);
        Ok(token)
    }

    /// The handle of an outstanding `open` of `module`, and `None` for
    /// every other wait: what tells a `done` carrying a cookie from a
    /// `done` carrying the caller's own answer.
    pub fn cookie_of(&self, module: ModuleId, own: u64) -> Option<Handle> {
        self.opening_of(module, own).map(|opening| opening.handle)
    }

    /// The opening's handle, served Driver and dispatch context, kept after
    /// its caller has collected or abandoned the answer.
    pub fn opening_of(&self, module: ModuleId, own: u64) -> Option<Opening> {
        self.by_driver.get(&(module, own))?.opening
    }

    /// The Container an outstanding listing of `module` is of, and
    /// `None` for every other wait: what tells a `done` that fills a
    /// cache from one that does not.
    pub fn listed_of(&self, module: ModuleId, own: u64) -> Option<Rd> {
        let producer = self.by_driver.get(&(module, own))?;
        self.by_token.get(&producer.token)?.listing
    }

    /// The Driver finished; returns the handle the wait counted against.
    pub fn done(
        &mut self,
        module: ModuleId,
        own: u64,
        outcome: Outcome,
        decls: &BTreeMap<Hash, Decl>,
    ) -> Result<Option<Handle>, Error> {
        let producer =
            self.by_driver.remove(&(module, own)).ok_or(Error::Invalid)?;
        let token = producer.token;
        let wait = self.by_token.get_mut(&token).ok_or(Error::Invalid)?;
        if matches!(wait.state, State::Waiting) {
            wait.state = State::Done(checked(outcome, wait.call, decls));
        }
        Ok(wait.handle)
    }

    /// Pending with the same token while waiting; the terminal outcome
    /// once, including Busy, then the token is gone.
    /// `Denied` to any caller but the one the answer is owed to, whose
    /// bytes these are.
    pub fn ask(
        &mut self,
        caller: Caller,
        token: Token,
    ) -> Result<Reply<Out>, Error> {
        let wait = self.by_token.get(&token).ok_or(Error::Invalid)?;
        if wait.caller != caller {
            return Err(Error::Denied);
        }
        let outcome = match &wait.state {
            State::Waiting => return Ok(Reply::Pending(token)),
            State::Done(outcome) => outcome.clone(),
            State::Cancelled => Err(Error::Cancelled),
        };
        self.by_token.remove(&token);
        Ok(Reply::Ready(outcome))
    }

    pub(crate) fn waiting(&self, token: Token) -> bool {
        self.by_token
            .get(&token)
            .is_some_and(|wait| matches!(wait.state, State::Waiting))
    }

    /// Every outstanding token with its wait; the core writes them.
    pub fn all(&self) -> impl Iterator<Item = (Token, &Wait)> {
        self.by_token.iter().map(|(token, wait)| (*token, wait))
    }

    /// Mark a waiting token; a finished one is left alone. Answers the
    /// handle of an `open` that was still waiting; producer provenance
    /// remains for a later cookie. `Denied` to anyone else.
    pub fn cancel(
        &mut self,
        caller: Caller,
        token: Token,
    ) -> Result<Option<Handle>, Error> {
        let wait = self.by_token.get(&token).ok_or(Error::Invalid)?;
        if wait.caller != caller {
            return Err(Error::Denied);
        }
        Ok(self.stop(token))
    }

    /// The marking alone, for the Kernel's own reasons rather than a
    /// caller's `Cancel`: no caller to check, and an unknown or
    /// finished token is nothing to do.
    fn stop(&mut self, token: Token) -> Option<Handle> {
        let wait = self.by_token.get_mut(&token)?;
        if !matches!(wait.state, State::Waiting) {
            return None;
        }
        wait.state = State::Cancelled;
        if wait.opening { wait.handle } else { None }
    }

    /// A Module is gone: nothing will finish its waits, so a caller's
    /// `Ask` answers `Cancelled` instead of remaining Pending. A token
    /// already done keeps its outcome.
    pub fn ended(&mut self, module: ModuleId) {
        let of_it = |(m, _): &&(ModuleId, u64)| *m == module;
        let mine: Vec<(ModuleId, u64)> =
            self.by_driver.keys().filter(of_it).copied().collect();
        let gone: Vec<Token> = mine
            .iter()
            .filter_map(|key| {
                self.by_driver.remove(key).map(|producer| producer.token)
            })
            .collect();
        for token in gone {
            self.stop(token);
        }
    }

    /// The caller owed these answers is gone: no `Ask` will ever come
    /// for them, so the waits go rather than stand in the table for
    /// ever. Answers the handles of its `open`s that were still
    /// waiting, as a `Cancel` does, but retains their producer entries
    /// to close any cookie that arrives later.
    pub fn caller_end(&mut self, caller: Caller) -> Vec<Handle> {
        let mine: BTreeSet<Token> = self
            .by_token
            .iter()
            .filter(|(_, wait)| wait.caller == caller)
            .map(|(token, _)| *token)
            .collect();
        self.by_driver.retain(|_, producer| {
            producer.opening.is_some() || !mine.contains(&producer.token)
        });
        mine.iter()
            .filter_map(|token| self.by_token.remove(token))
            .filter(|wait| wait.opening && matches!(wait.state, State::Waiting))
            .filter_map(|wait| wait.handle)
            .collect()
    }
}

/// A call can finish only with one value of its declared output type.
fn checked(
    outcome: Outcome,
    call: Option<(Hash, u16)>,
    decls: &BTreeMap<Hash, Decl>,
) -> Outcome {
    match (call, outcome) {
        (Some((api, method)), Ok(Out::Bytes(bytes))) => {
            check_reply(decls, api, method, &bytes).map(|()| Out::Bytes(bytes))
        }
        (Some(_), Ok(_)) => Err(Error::Invalid),
        (_, outcome) => outcome,
    }
}
