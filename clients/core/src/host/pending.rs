//! Local deferred calls retain provider tokens and checked output contracts.

use super::{
    BTreeMap, Decl, Error, Handle, Hash, ModuleId, Out, Outcome, Rd, Reply,
    Token, Vec, check_reply,
};

// Match owned admission; refuse before entering another deferred call.
const CALLS: usize = 16;

enum Phase {
    Waiting,
    Ready(Outcome),
}

struct Wait {
    token: Token,
    caller: ModuleId,
    provider: ModuleId,
    native: Option<Token>,
    finished: bool,
    h: Handle,
    rd: Rd,
    call: (Hash, u16),
    phase: Phase,
    observed: bool,
}

pub(super) struct Pending {
    next: u64,
    waits: Vec<Wait>,
}

impl Default for Pending {
    fn default() -> Self {
        Self { next: super::LOCAL_BASE, waits: Vec::new() }
    }
}

impl Pending {
    pub(super) fn issued(&self, token: Token) -> bool {
        (super::LOCAL_BASE..self.next).contains(&token.0)
    }

    pub(super) fn reserve(
        &mut self,
        caller: ModuleId,
        provider: ModuleId,
        h: Handle,
        rd: Rd,
        call: (Hash, u16),
    ) -> Result<Token, Error> {
        if self.waits.len() == CALLS {
            return Err(Error::Busy);
        }
        let token = Token(self.next);
        self.next = self.next.checked_add(1).ok_or(Error::NoSpace)?;
        self.waits.push(Wait {
            token,
            caller,
            provider,
            native: None,
            finished: false,
            h,
            rd,
            call,
            phase: Phase::Waiting,
            observed: false,
        });
        Ok(token)
    }

    pub(super) fn bind(
        &mut self,
        token: Token,
        native: Token,
    ) -> Result<(), Error> {
        let provider = self.wait(token)?.provider;
        let duplicate = self.waits.iter().any(|wait| {
            wait.provider == provider
                && wait.native == Some(native)
                && !wait.finished
        });
        if duplicate {
            self.discard(token);
            return Err(Error::Invalid);
        }
        self.wait(token)?.native = Some(native);
        Ok(())
    }

    fn wait(&mut self, token: Token) -> Result<&mut Wait, Error> {
        self.waits
            .iter_mut()
            .find(|wait| wait.token == token)
            .ok_or(Error::Invalid)
    }

    pub(super) fn discard(&mut self, token: Token) {
        self.waits.retain(|wait| wait.token != token);
    }

    pub(super) fn ask(&mut self, caller: ModuleId, token: Token) -> Reply<Out> {
        self.asked(caller, token).unwrap_or_else(Reply::err)
    }

    fn asked(
        &mut self,
        caller: ModuleId,
        token: Token,
    ) -> Result<Reply<Out>, Error> {
        let wait = self.wait(token)?;
        if wait.caller != caller {
            return Err(Error::Denied);
        }
        if wait.observed {
            return Err(Error::Invalid);
        }
        let Phase::Ready(outcome) = &wait.phase else {
            return Ok(Reply::Pending(token));
        };
        let outcome = outcome.clone();
        wait.observed = true;
        if wait.finished {
            self.discard(token);
        }
        Ok(Reply::Ready(outcome))
    }

    fn completed(
        &self,
        caller: ModuleId,
        token: Token,
    ) -> Result<Option<(ModuleId, Token)>, Error> {
        let wait = self
            .waits
            .iter()
            .find(|wait| wait.token == token)
            .ok_or(Error::Invalid)?;
        if wait.caller != caller {
            return Err(Error::Denied);
        }
        if wait.observed {
            return Err(Error::Invalid);
        }
        Ok(wait
            .finished
            .then_some(wait.native)
            .flatten()
            .map(|native| (wait.provider, native)))
    }

    fn rejected(&mut self, token: Token, error: Error) {
        let Ok(wait) = self.wait(token) else { return };
        if matches!(wait.phase, Phase::Ready(Ok(_))) {
            wait.phase = Phase::Ready(Err(error));
        }
    }

    fn needed(&self, provider: ModuleId, native: Token) -> bool {
        self.waits.iter().any(|wait| {
            wait.provider == provider
                && wait.native == Some(native)
                && !wait.observed
        })
    }

    pub(super) fn cancel(&mut self, caller: ModuleId, token: Token) -> Outcome {
        let wait = self.wait(token)?;
        if wait.caller != caller {
            return Err(Error::Denied);
        }
        if wait.observed {
            return Err(Error::Invalid);
        }
        wait.failed(Error::Cancelled);
        Ok(Out::Unit)
    }

    pub(super) fn done(
        &mut self,
        provider: ModuleId,
        native: Token,
        outcome: Outcome,
        decls: &BTreeMap<Hash, Decl>,
    ) -> Result<(), Error> {
        let at = self
            .waits
            .iter()
            .position(|wait| {
                wait.provider == provider
                    && wait.native == Some(native)
                    && !wait.finished
            })
            .ok_or(Error::Invalid)?;
        let wait = &mut self.waits[at];
        wait.finished = true;
        if wait.observed {
            self.waits.remove(at);
            return Ok(());
        }
        if matches!(wait.phase, Phase::Waiting) {
            wait.phase = Phase::Ready(checked(outcome, wait.call, decls));
        }
        Ok(())
    }

    pub(super) fn closed(&mut self, h: Handle) {
        self.waits
            .iter_mut()
            .filter(|wait| wait.h == h)
            .for_each(|wait| wait.failed(Error::Closed));
    }

    pub(super) fn missing(&mut self, exists: impl Fn(Rd) -> bool) {
        self.waits
            .iter_mut()
            .filter(|wait| !exists(wait.rd))
            .for_each(|wait| wait.failed(Error::Gone));
    }

    pub(super) fn unloaded(&mut self, module: ModuleId) {
        self.waits.iter_mut().for_each(|wait| wait.unloaded(module));
        self.waits.retain(|wait| !wait.observed || !wait.finished);
    }
}

impl Wait {
    fn failed(&mut self, error: Error) {
        if matches!(self.phase, Phase::Waiting) {
            self.phase = Phase::Ready(Err(error));
        }
    }

    fn unloaded(&mut self, module: ModuleId) {
        if self.caller == module {
            self.observed = true;
        }
        if self.provider == module {
            self.finished = true;
            self.failed(Error::Gone);
        }
    }
}

fn checked(
    outcome: Outcome,
    (api, method): (Hash, u16),
    decls: &BTreeMap<Hash, Decl>,
) -> Outcome {
    match outcome {
        Ok(Out::Bytes(bytes)) => {
            check_reply(decls, api, method, &bytes).map(|()| Out::Bytes(bytes))
        }
        Ok(_) => Err(Error::Invalid),
        Err(error) => Err(error),
    }
}

use super::{Host, Op, local_call};

impl Host {
    pub(super) fn submitted(&self, caller: ModuleId, op: Op) -> Reply<Out> {
        match op {
            Op::Ask { token } if self.pending.borrow().issued(token) => {
                self.collect_local(caller, token).unwrap_or_else(Reply::err)
            }
            Op::Cancel { token } if self.pending.borrow().issued(token) => {
                Reply::Ready(self.pending.borrow_mut().cancel(caller, token))
            }
            Op::Done { token, outcome } => Reply::Ready(
                self.local_done(caller, token, outcome).map(|()| Out::Unit),
            ),
            Op::Call { h, api, method, input }
                if self.deferred(h, api, method) =>
            {
                self.deferred_reply(caller, h, api, method, &input)
                    .unwrap_or_else(Reply::err)
            }
            op => Reply::Ready(self.run(caller, op)),
        }
    }

    fn collect_local(
        &self,
        caller: ModuleId,
        token: Token,
    ) -> Result<Reply<Out>, Error> {
        let ready = self.pending.borrow().completed(caller, token)?;
        if let Some((provider, native)) = ready
            && let Err(error) = self.collect_history(provider, native)
        {
            self.pending.borrow_mut().rejected(token, error);
        }
        Ok(self.pending.borrow_mut().ask(caller, token))
    }

    fn collect_history(
        &self,
        provider: ModuleId,
        native: Token,
    ) -> Result<(), Error> {
        let binding = self
            .drafts
            .borrow()
            .as_ref()
            .filter(|binding| binding.module == provider)
            .map(|binding| binding.buffers.clone());
        let Some(buffers) = binding else { return Ok(()) };
        let buffers = buffers.upgrade().ok_or(Error::Gone)?;
        buffers.take_history(&self.calls(provider), native)
    }

    pub(crate) fn history_needed(&self, native: Token) -> bool {
        let module =
            self.drafts.borrow().as_ref().map(|binding| binding.module);
        module
            .is_some_and(|module| self.pending.borrow().needed(module, native))
    }

    fn deferred(&self, h: Handle, api: Hash, method: u16) -> bool {
        let rd = self.state.borrow().handles.get(&h).map(|slot| slot.rd);
        let Some(rd) = rd else { return false };
        let buffers = self
            .drafts
            .borrow()
            .as_ref()
            .and_then(|binding| binding.buffers.upgrade());
        buffers.is_some_and(|buffers| buffers.deferred_call(rd, api, method))
    }

    fn deferred_reply(
        &self,
        caller: ModuleId,
        h: Handle,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Result<Reply<Out>, Error> {
        let _depth = self.deeper().ok_or(Error::Busy)?;
        let (slot, provider, driver) = local_call(self, h, api, method, input)?;
        let token = self.pending.borrow_mut().reserve(
            caller,
            provider,
            h,
            slot.rd,
            (api, method),
        )?;
        let reply =
            driver.call(&self.calls(provider), slot.cookie, api, method, input);
        self.local_reply(token, reply)
    }

    fn local_reply(
        &self,
        token: Token,
        reply: Reply<Vec<u8>>,
    ) -> Result<Reply<Out>, Error> {
        if let Reply::Pending(native) = reply {
            self.pending.borrow_mut().bind(token, native)?;
            return Ok(Reply::Pending(token));
        }
        let Reply::Ready(outcome) = reply else { unreachable!() };
        let call = self.pending.borrow_mut().wait(token)?.call;
        self.pending.borrow_mut().discard(token);
        Ok(Reply::Ready(checked(
            outcome.map(Out::Bytes),
            call,
            &self.state.borrow().decls,
        )))
    }

    pub(super) fn local_done(
        &self,
        provider: ModuleId,
        token: Token,
        outcome: Outcome,
    ) -> Result<(), Error> {
        self.pending.borrow_mut().done(
            provider,
            token,
            outcome,
            &self.state.borrow().decls,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reovim_text_api::history;

    fn begin(pending: &mut Pending, caller: u32, provider: u32) -> Token {
        let token = pending
            .reserve(
                ModuleId(caller),
                ModuleId(provider),
                Handle(9),
                Rd(10),
                (history::hash(), 2),
            )
            .unwrap();
        pending.bind(token, Token(1)).unwrap();
        token
    }

    fn decls() -> BTreeMap<Hash, Decl> {
        let decl = history::decl();
        BTreeMap::from([(decl.hash(), decl)])
    }

    #[test]
    fn caller_and_provider_identities_scope_every_completion() {
        let mut pending = Pending::default();
        let a = begin(&mut pending, 1, 7);
        let b = begin(&mut pending, 2, 8);
        assert_eq!(pending.ask(ModuleId(2), a), Reply::err(Error::Denied));
        assert_eq!(pending.cancel(ModuleId(2), a), Err(Error::Denied));
        assert_eq!(
            pending.done(ModuleId(9), Token(1), Err(Error::Busy), &decls()),
            Err(Error::Invalid)
        );
        assert_eq!(pending.ask(ModuleId(1), a), Reply::Pending(a));
        pending
            .done(ModuleId(7), Token(1), Ok(Out::Bytes(Vec::new())), &decls())
            .unwrap();
        assert_eq!(
            pending.ask(ModuleId(1), a),
            Reply::ok(Out::Bytes(Vec::new()))
        );
        assert_eq!(pending.ask(ModuleId(1), a), Reply::err(Error::Invalid));
        pending
            .done(ModuleId(8), Token(1), Err(Error::Busy), &decls())
            .unwrap();
        assert_eq!(pending.ask(ModuleId(2), b), Reply::err(Error::Busy));
        assert_eq!(pending.ask(ModuleId(2), b), Reply::err(Error::Invalid));
    }

    #[test]
    fn cancelled_observation_does_not_rebind_an_unfinished_provider_token() {
        let mut pending = Pending::default();
        let a = begin(&mut pending, 1, 7);
        assert_eq!(pending.cancel(ModuleId(1), a), Ok(Out::Unit));
        assert_eq!(pending.ask(ModuleId(1), a), Reply::err(Error::Cancelled));
        let b = pending
            .reserve(
                ModuleId(1),
                ModuleId(7),
                Handle(9),
                Rd(10),
                (history::hash(), 2),
            )
            .unwrap();
        assert_eq!(pending.bind(b, Token(1)), Err(Error::Invalid));
        pending
            .done(ModuleId(7), Token(1), Ok(Out::Bytes(Vec::new())), &decls())
            .unwrap();
        let c = begin(&mut pending, 1, 7);
        assert_ne!(c, a);
        assert_eq!(pending.ask(ModuleId(1), c), Reply::Pending(c));
        assert_eq!(pending.ask(ModuleId(1), a), Reply::err(Error::Invalid));
    }

    #[test]
    fn done_values_fit_the_original_call_and_cannot_be_overwritten() {
        let mut pending = Pending::default();
        let a = begin(&mut pending, 1, 7);
        pending.done(ModuleId(7), Token(1), Ok(Out::Unit), &decls()).unwrap();
        assert_eq!(pending.ask(ModuleId(1), a), Reply::err(Error::Invalid));
        let b = begin(&mut pending, 1, 7);
        pending
            .done(ModuleId(7), Token(1), Ok(Out::Bytes(Vec::new())), &decls())
            .unwrap();
        assert_eq!(pending.cancel(ModuleId(1), b), Ok(Out::Unit));
        assert_eq!(
            pending.ask(ModuleId(1), b),
            Reply::ok(Out::Bytes(Vec::new()))
        );
    }

    #[test]
    fn lifetime_errors_keep_the_provider_binding_until_it_retires() {
        let mut pending = Pending::default();
        let a = begin(&mut pending, 1, 7);
        pending.closed(Handle(9));
        assert_eq!(pending.ask(ModuleId(1), a), Reply::err(Error::Closed));
        pending
            .done(ModuleId(7), Token(1), Ok(Out::Bytes(Vec::new())), &decls())
            .unwrap();
        let b = begin(&mut pending, 1, 7);
        pending.missing(|_| false);
        assert_eq!(pending.ask(ModuleId(1), b), Reply::err(Error::Gone));
        pending.unloaded(ModuleId(7));
        let c = begin(&mut pending, 1, 7);
        pending.unloaded(ModuleId(7));
        assert_eq!(pending.ask(ModuleId(1), c), Reply::err(Error::Gone));
    }

    #[test]
    fn admission_is_bounded_before_another_deferred_call_enters() {
        let mut pending = Pending::default();
        for _ in 0..CALLS {
            pending
                .reserve(
                    ModuleId(1),
                    ModuleId(7),
                    Handle(9),
                    Rd(10),
                    (history::hash(), 2),
                )
                .unwrap();
        }
        assert_eq!(
            pending.reserve(
                ModuleId(1),
                ModuleId(7),
                Handle(9),
                Rd(10),
                (history::hash(), 2)
            ),
            Err(Error::Busy)
        );
    }
}
