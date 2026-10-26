//! Editing policy for the Client's ordered pointer observations.

use crate::{Editor, Stay};
use reovim_client_api::chrome::rows::Position;
use reovim_client_api::windows::{pointer, pointer_rows};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{cell, decode, ops};

impl Editor {
    pub(super) fn pointer_input(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(h) = self.pointer.get() else { return Ok(()) };
        let mut events: alloc::vec::Vec<pointer::Event> =
            alloc::vec::Vec::new();
        let mut taken = 0;
        while taken < 4 && Self::pointer_take(ctx, h, &mut events)? {
            taken += 1;
        }
        events.iter().try_for_each(|event| self.pointer_apply(ctx, event))
    }

    fn pointer_take(
        ctx: &dyn Calls,
        h: reovim_kernel_interface::Handle,
        events: &mut alloc::vec::Vec<pointer::Event>,
    ) -> Result<bool, Error> {
        let bytes = ops::read(ctx, h, 0, 512)?;
        let Some(event) = read_event(&bytes)? else { return Ok(false) };
        append(events, event);
        Ok(true)
    }

    fn pointer_apply(
        &self,
        ctx: &dyn Calls,
        event: &pointer::Event,
    ) -> Result<(), Error> {
        if !matches!((event.action, event.button), (1, 1) | (3 | 4, 0)) {
            return Ok(());
        }
        let stay = self.stays.borrow().get(&event.window).cloned();
        let Some(stay) = stay else { return Ok(()) };
        let result = Self::pointer_position(ctx, &stay, event).and_then(|p| {
            self.vim.borrow_mut().pointed(event.window, p, event.action == 1)
        });
        match result {
            Ok(effect) => self.performed(ctx, effect),
            Err(
                Error::Stale
                | Error::Gone
                | Error::Invalid
                | Error::Busy
                | Error::Unsupported
                | Error::Closed,
            ) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn pointer_position(
        mut ctx: &dyn Calls,
        stay: &Stay,
        event: &pointer::Event,
    ) -> Result<Position, Error> {
        let layout = cell::resolve(ctx, stay.window, "layout")?;
        let h = ctx.open(layout, Rights::READ)?;
        let result =
            position(&mut pointer_rows::Call(&mut ctx, h), stay, event);
        let closed = ops::close(ctx, h);
        result.and_then(|position| closed.map(|()| position))
    }
}

fn merge_wheel(a: &pointer::Event, b: &pointer::Event) -> bool {
    a.action == 3
        && b.action == 3
        && a.window == b.window
        && a.mapping == b.mapping
        && a.modifiers == b.modifiers
        && a.host_momentum == b.host_momentum
        && a.dx == 0
        && b.dx == 0
        && a.dy.signum() == b.dy.signum()
}

fn read_event(bytes: &[u8]) -> Result<Option<pointer::Event>, Error> {
    if bytes.is_empty() { Ok(None) } else { decode(bytes).map(Some) }
}

fn append(events: &mut alloc::vec::Vec<pointer::Event>, event: pointer::Event) {
    if let Some(last) = events.last_mut()
        && merge_wheel(last, &event)
    {
        last.dy = last.dy.saturating_add(event.dy);
        return;
    }
    events.push(event);
}

fn position(
    call: &mut pointer_rows::Call<'_, &dyn Calls>,
    stay: &Stay,
    event: &pointer::Event,
) -> Result<Position, Error> {
    let stamp = call.metrics()?.stamp;
    if stamp.mapping != event.mapping {
        return Err(Error::Stale);
    }
    if stamp.over != stay.draft {
        return Err(Error::Stale);
    }
    match event.action {
        1 => call.hit(pointer_rows::Hit {
            stamp,
            row: event.row,
            col: event.col,
        }),
        3 => call.scroll(pointer_rows::Scroll { stamp, delta: event.dy }),
        4 => call.seek(pointer_rows::Seek {
            stamp,
            row: u64::try_from(event.row).map_err(|_| Error::Invalid)?,
        }),
        _ => Err(Error::Invalid),
    }
}
