#![no_std]
#![forbid(unsafe_code)]
//! A bounded picker in a focused chrome region.

extern crate alloc;

mod candidates;
mod session;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use reovim_client_api::chrome::{pick_owner, picker, regions};
use reovim_client_api::{BAR, NONE, part, resolver, window};
use reovim_client_region::{Surface, messages::Stream};
use reovim_client_sh::Act;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::{cell, encode, ops, walk::ROOT};
use session::{Change, Session};

/// The portable picker, ready for its Client's composition.
#[must_use]
pub fn boot() -> Booted {
    let picker = Rc::new(Picker::default());
    Booted { module: picker.clone(), drivers: alloc::vec![picker] }
}

#[derive(Default)]
struct Picker {
    surface: Surface,
    cells: OnceCell<Cells>,
    state: RefCell<State>,
    messages: Stream,
}

struct Cells {
    view: Rd,
    text: Rd,
    open: Rd,
    regions: Rd,
}

#[derive(Default)]
struct State {
    active: Option<Session>,
    busy: bool,
    text: String,
    epoch: u64,
}

impl Module for Picker {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, "picker", &[resolver::decl()])?;
        let view = ops::lookup(ctx, home, "view")?;
        let text = ctx.register(DriverId(0), home, Some("text"))?;
        ctx.report(text, Flags::READ, &[])?;
        let open = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(open, Flags::WRITE, &[picker::decl()])?;
        self.messages.start(ctx, home)?;
        self.cells
            .set(Cells {
                view,
                text,
                open,
                regions: cell::resolve(ctx, ROOT, "/self/dev/regions")?,
            })
            .map_err(|_| Error::Busy)
    }
}

impl Driver for Picker {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if let Some(read) = self.messages.read(Rd(rd), at, len) {
            return read.into();
        }
        let Some(cells) = self.cells.get() else {
            return Reply::err(Error::Closed);
        };
        if Rd(rd) == cells.view {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        if Rd(rd) == cells.text {
            return Reply::ok(part(
                self.state.borrow().text.as_bytes(),
                at,
                len,
            ));
        }
        Reply::err(Error::Unsupported)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let Some(cells) = self.cells.get() else {
            return Reply::err(Error::Closed);
        };
        if Rd(rd) == cells.open && api == picker::hash() {
            return picker::dispatch(self, ctx, Rd(rd), method, input).into();
        }
        if Rd(rd) == cells.view && api == resolver::hash() {
            return resolver::dispatch(self, ctx, Rd(rd), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl picker::Api for Picker {
    fn children(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Open,
    ) -> Result<u64, Error> {
        self.opened(
            ctx,
            args.owner,
            &args.prompt,
            Some(args.source),
            false,
            || session::children(ctx, args.source),
        )
    }

    fn items(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Items,
    ) -> Result<u64, Error> {
        self.opened(ctx, args.owner, &args.prompt, None, false, || {
            Ok(args.items)
        })
    }
    fn start(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Start,
    ) -> Result<u64, Error> {
        let epoch =
            self.opened(ctx, args.owner, &args.prompt, None, true, || {
                Ok(Vec::new())
            })?;
        if args.live {
            let mut state = self.state.borrow_mut();
            let session = state.active.as_mut().ok_or(Error::Closed)?;
            session.live = true;
            let query = session.query(epoch);
            let owner = session.handle();
            drop(state);
            self.notify_query(ctx, owner, query)?;
        }
        Ok(epoch)
    }

    fn append(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Batch,
    ) -> Result<(), Error> {
        self.updated(ctx, args.owner, args.epoch, true, |session| {
            session.append(args.items, args.done, args.status).map(|()| true)
        })
    }

    fn cancel(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Cancel,
    ) -> Result<(), Error> {
        let Some(session) = self.owned(args.owner, args.epoch, false)? else {
            return Ok(());
        };
        let result = self.ended(ctx, session, None, true);
        self.state.borrow_mut().busy = false;
        result
    }

    fn replace(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Replacement,
    ) -> Result<(), Error> {
        self.updated(ctx, args.owner, args.epoch, false, |session| {
            session.replace(args).map(|()| true)
        })
    }

    fn preview(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: picker::Preview,
    ) -> Result<(), Error> {
        self.updated(ctx, args.owner, args.epoch, false, |session| {
            Ok(session.preview(args.id, args.text))
        })
    }
}

impl resolver::Api for Picker {
    fn resolve(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        input: resolver::Input,
    ) -> Result<resolver::Outcome, Error> {
        self.input(ctx, &input)?;
        Ok(resolver::Outcome::Nothing)
    }
}

impl Picker {
    fn opened(
        &self,
        ctx: &dyn Calls,
        owner: Rd,
        prompt: &str,
        source: Option<Rd>,
        loading: bool,
        items: impl FnOnce() -> Result<Vec<picker::Item>, Error>,
    ) -> Result<u64, Error> {
        let mut state = self.state.borrow_mut();
        if state.busy || state.active.is_some() {
            return Err(Error::Busy);
        }
        state.epoch = state.epoch.checked_add(1).ok_or(Error::NoSpace)?;
        let epoch = state.epoch;
        state.busy = true;
        drop(state);
        let result = Session::prepare(ctx, owner, prompt, source, items)
            .and_then(|mut session| {
                session.loading = loading;
                session.epoch = epoch;
                self.install(ctx, session).map(|()| epoch)
            });
        self.state.borrow_mut().busy = false;
        result
    }

    fn install(&self, ctx: &dyn Calls, session: Session) -> Result<(), Error> {
        let view = self.cells.get().ok_or(Error::Closed)?.view;
        if let Err(error) = self.focus(ctx, view) {
            session.finish(ctx, None, false)?;
            return Err(error);
        }
        self.state.borrow_mut().active = Some(session);
        ctx.changed(view, Kind::Modify)
    }

    fn focus(&self, mut ctx: &dyn Calls, view: Rd) -> Result<(), Error> {
        let rd = self.cells.get().ok_or(Error::Closed)?.regions;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = regions::Call(&mut ctx, h).focus(view);
        ops::close(ctx, h)?;
        result
    }

    fn take(&self) -> Result<Option<Session>, Error> {
        let mut state = self.state.borrow_mut();
        if state.busy {
            return Err(Error::Busy);
        }
        state.busy = true;
        Ok(state.active.take())
    }

    fn owned(
        &self,
        owner: Rd,
        epoch: u64,
        loading: bool,
    ) -> Result<Option<Session>, Error> {
        let mut state = self.state.borrow_mut();
        if state.busy {
            return Err(Error::Busy);
        }
        if epoch < state.epoch {
            return Ok(None);
        }
        if epoch > state.epoch {
            return Err(Error::Invalid);
        }
        let Some(session) = state.active.as_ref() else {
            return Ok(None);
        };
        if session.owner != owner || (loading && !session.loading) {
            return Err(Error::Invalid);
        }
        state.busy = true;
        Ok(state.active.take())
    }

    fn next_epoch(&self) -> Result<u64, Error> {
        let mut state = self.state.borrow_mut();
        state.epoch = state.epoch.checked_add(1).ok_or(Error::NoSpace)?;
        Ok(state.epoch)
    }

    fn updated(
        &self,
        ctx: &dyn Calls,
        owner: Rd,
        epoch: u64,
        loading: bool,
        update: impl FnOnce(&mut Session) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let Some(mut session) = self.owned(owner, epoch, loading)? else {
            return Ok(());
        };
        let chosen = session.preview_choice();
        let changed = match update(&mut session) {
            Ok(changed) => changed,
            Err(error) => {
                let result = self.rejected(ctx, session, error);
                self.state.borrow_mut().busy = false;
                return result;
            }
        };
        let preview = session
            .preview_choice()
            .filter(|next| Some(next) != chosen.as_ref());
        let handle = session.handle();
        self.state.borrow_mut().active = Some(session);
        self.state.borrow_mut().busy = false;
        if changed {
            ctx.changed(
                self.cells.get().ok_or(Error::Closed)?.view,
                Kind::Modify,
            )?;
        }
        if let Some(choice) = preview {
            self.notify_preview(ctx, handle, choice)?;
        }
        Ok(())
    }

    fn notify_query(
        &self,
        mut ctx: &dyn Calls,
        owner: reovim_kernel_interface::Handle,
        query: pick_owner::Query,
    ) -> Result<(), Error> {
        let epoch = query.epoch;
        let result = pick_owner::Call(&mut ctx, owner).query(query);
        self.callback_result(ctx, epoch, result)
    }

    fn notify_preview(
        &self,
        mut ctx: &dyn Calls,
        owner: reovim_kernel_interface::Handle,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        let epoch = choice.epoch;
        let result = pick_owner::Call(&mut ctx, owner).preview(choice);
        self.callback_result(ctx, epoch, result)
    }

    fn callback_result(
        &self,
        ctx: &dyn Calls,
        epoch: u64,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        let Err(error) = result else {
            return Ok(());
        };
        if self.state.borrow().epoch != epoch {
            return Ok(());
        }
        let session = self.take()?;
        let result = session
            .map_or(Ok(()), |session| self.ended(ctx, session, None, true));
        self.state.borrow_mut().busy = false;
        result?;
        self.messages.push(
            ctx,
            3,
            &alloc::format!("picker: callback: {error:?}"),
        )
    }

    fn rejected(
        &self,
        ctx: &dyn Calls,
        session: Session,
        error: Error,
    ) -> Result<(), Error> {
        self.ended(ctx, session, None, true)?;
        self.messages.push(
            ctx,
            3,
            &alloc::format!("picker: append refused: {error:?}"),
        )?;
        Err(error)
    }

    fn input(
        &self,
        ctx: &dyn Calls,
        input: &resolver::Input,
    ) -> Result<(), Error> {
        let Some(mut session) = self.take()? else {
            self.state.borrow_mut().busy = false;
            return Err(Error::Invalid);
        };
        let before = String::from(session.text());
        let chosen = session.preview_choice();
        let result = session.input(input);
        let query = match self.query_change(&mut session, &before) {
            Ok(query) => query,
            Err(error) => {
                let result = self.rejected(ctx, session, error);
                self.state.borrow_mut().busy = false;
                return result;
            }
        };
        let preview = session
            .preview_choice()
            .filter(|next| Some(next) != chosen.as_ref());
        if let Some(choice) = &preview {
            session.preview(choice.id, String::new());
        }
        let handle = session.handle();
        let outcome = match result {
            Ok(Act::Quit) => self.ended(ctx, session, None, true),
            Ok(Act::Submit(_)) if session.chosen().is_some() => {
                let chosen = session.chosen();
                self.ended(ctx, session, chosen, true)
            }
            result => {
                self.state.borrow_mut().active = Some(session);
                result.map(|_| ())
            }
        };
        self.state.borrow_mut().busy = false;
        outcome?;
        if let Some(query) = query {
            self.notify_query(ctx, handle, query)?;
        }
        if let Some(choice) = preview {
            self.notify_preview(ctx, handle, choice)?;
        }
        Ok(())
    }

    fn query_change(
        &self,
        session: &mut Session,
        before: &str,
    ) -> Result<Option<pick_owner::Query>, Error> {
        if !session.live || session.text() == before {
            return Ok(None);
        }
        Ok(Some(session.query(self.next_epoch()?)))
    }

    fn ended(
        &self,
        ctx: &dyn Calls,
        session: Session,
        id: Option<u64>,
        notify: bool,
    ) -> Result<(), Error> {
        let focused = self.focus(ctx, NONE);
        let changed = self.cells.get().map_or(Err(Error::Closed), |cells| {
            ctx.changed(cells.view, Kind::Modify)
        });
        if let Err(error) = session.finish(ctx, id, notify) {
            self.messages.push(
                ctx,
                3,
                &alloc::format!("picker: callback: {error:?}"),
            )?;
        }
        focused.and(changed)
    }

    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let mut session = self.take()?;
        let result = self.render(ctx, &mut session);
        let mut state = self.state.borrow_mut();
        state.active = session;
        state.busy = false;
        result
    }

    fn render(
        &self,
        ctx: &dyn Calls,
        session: &mut Option<Session>,
    ) -> Result<Vec<u8>, Error> {
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let change = session.as_mut().map(|s| s.refresh(ctx)).transpose();
        match change {
            Ok(Some(Change::OwnerGone | Change::SourceGone)) => {
                let notify = matches!(change, Ok(Some(Change::SourceGone)));
                let ended = session.take().ok_or(Error::Invalid)?;
                self.ended(ctx, ended, None, notify)?;
            }
            Err(error) => self.messages.push(
                ctx,
                3,
                &alloc::format!("picker: source: {error:?}"),
            )?,
            _ => {}
        }
        let size = self.surface.region()?.size(ctx)?;
        let (text, view) = session.as_mut().map_or_else(
            || {
                (
                    String::new(),
                    window::View {
                        over: NONE,
                        top: 0,
                        cursor: 0,
                        shape: BAR,
                        spans: Vec::new(),
                        status: String::new(),
                    },
                )
            },
            |session| session.render(cells.text, &size),
        );
        let changed = self.state.borrow().text != text;
        self.state.borrow_mut().text = text;
        if changed {
            ctx.changed(cells.text, Kind::Modify)?;
        }
        Ok(encode(&view))
    }
}
