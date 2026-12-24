//! Ordered pointer observations and explicit scrolling policy.

use super::{
    Calls, Dev, Error, Flags, Handle, Held, Kind, NONE, PanePart, Rd, Vec,
    VecDeque, decode, encode,
};
use reovim_client_api::chrome::rows;
use reovim_client_api::windows::{pointer, pointer_rows, scrolling};

pub(super) struct Stream {
    held: VecDeque<pointer::Event>,
    next: u64,
}

impl Stream {
    pub(super) const fn new() -> Self {
        Self { held: VecDeque::new(), next: 1 }
    }

    pub(super) const fn next(&self) -> u64 {
        self.next
    }
}

impl Dev {
    pub(super) fn layout_provider(&self, rd: Rd) -> Result<Handle, Error> {
        let state = self.state.borrow();
        let Some(Held::Within(window, PanePart::Layout)) = state.cells.get(&rd)
        else {
            return Err(Error::Invalid);
        };
        state.pane(*window)?.layout.ok_or(Error::Unsupported)
    }

    pub(super) fn pointer_cells(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        input: Rd,
    ) -> Result<(), Error> {
        let rw = Flags::READ.union(Flags::WRITE);
        self.add(
            ctx,
            input,
            "pointer",
            (rw, &[pointer::decl()]),
            Held::Pointer,
        )?;
        self.add(
            ctx,
            home,
            "scrolling",
            (rw, &[scrolling::decl()]),
            Held::Scrolling,
        )?;
        Ok(())
    }

    pub(super) fn pointer_read(
        &self,
        h: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut state = self.state.borrow_mut();
        let at = state.handles.get(&h).ok_or(Error::Invalid)?.at;
        let Some(event) = state.pointer.held.iter().find(|e| e.seq >= at)
        else {
            return Ok(Vec::new());
        };
        let bytes = encode(event);
        if bytes.len() > len {
            return Err(Error::Invalid);
        }
        let next = event.seq + 1;
        state.handles.get_mut(&h).ok_or(Error::Invalid)?.at = next;
        Ok(bytes)
    }

    pub(super) fn pointer_write(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let mut event: pointer::Event = decode(bytes)?;
        validate(&event)?;
        if event.window != NONE {
            self.window_id(event.window)?;
        }
        let now = self.host.upgrade().ok_or(Error::Gone)?.now();
        let mut state = self.state.borrow_mut();
        let next = state.pointer.next.checked_add(1).ok_or(Error::NoSpace)?;
        event.seq = state.pointer.next;
        event.when = now;
        event.source = state.client;
        state.pointer.next = next;
        let target = event.window;
        state.pointer.held.push_back(event);
        if state.pointer.held.len() > super::RING {
            state.pointer.held.pop_front();
        }
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        if target != NONE {
            ctx.changed(target, Kind::Modify)?;
        }
        Ok(bytes.len())
    }
}

fn validate(event: &pointer::Event) -> Result<(), Error> {
    if event.action > 4
        || event.button > 3
        || event.modifiers & !7 != 0
        || event.action == 1 && event.button == 0
        || matches!(event.action, 3 | 4) && event.button != 0
        || event.action == 4
            && (event.window == NONE || event.row < 0 || event.col != 0)
        || event.action != 3
            && (event.dy != 0 || event.dx != 0 || event.host_momentum)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl scrolling::Api for Dev {
    fn configure(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        kinetic: bool,
    ) -> Result<(), Error> {
        self.state.borrow_mut().kinetic = kinetic;
        ctx.changed(rd, Kind::Modify)
    }

    fn kinetic(&self, _: &dyn Calls, _: Rd) -> Result<bool, Error> {
        Ok(self.state.borrow().kinetic)
    }
}

impl pointer_rows::Api for Dev {
    fn pan(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: pointer_rows::Pan,
    ) -> Result<rows::Position, Error> {
        let position = pointer_rows::Call(&mut ctx, self.layout_provider(rd)?)
            .pan(request)?;
        ctx.changed(reovim_sdk::ops::parent(ctx, rd)?, Kind::Modify)?;
        Ok(position)
    }

    fn painted(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<pointer_rows::Metrics, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).painted()
    }

    fn facts(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<reovim_client_api::windows::windows::Facts, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).facts()
    }

    fn fold(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: pointer_rows::Hit,
    ) -> Result<reovim_client_api::folds::Closed, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).fold(request)
    }

    fn hit(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: pointer_rows::Hit,
    ) -> Result<rows::Position, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).hit(request)
    }

    fn scroll(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: pointer_rows::Scroll,
    ) -> Result<rows::Position, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).scroll(request)
    }

    fn seek(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: pointer_rows::Seek,
    ) -> Result<rows::Position, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).seek(request)
    }

    fn settle(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        top: u64,
    ) -> Result<pointer_rows::Room, Error> {
        let room = pointer_rows::Call(&mut ctx, self.layout_provider(rd)?)
            .settle(top)?;
        // The View may stay as it was, and yet there is a frame to draw.
        ctx.changed(reovim_sdk::ops::parent(ctx, rd)?, Kind::Modify)?;
        Ok(room)
    }

    fn metrics(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<pointer_rows::Metrics, Error> {
        pointer_rows::Call(&mut ctx, self.layout_provider(rd)?).metrics()
    }
}
