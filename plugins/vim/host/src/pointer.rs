//! Editing policy for the Client's ordered pointer observations.

use crate::{Editor, Stay};
use reovim_client_api::chrome::rows::Position;
use reovim_client_api::windows::{pointer, pointer_rows};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{cell, decode, ops};

impl Editor {
    pub(super) fn pointer_input(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(h) = self.pointer.get() else { return Ok(()) };
        // What comes in behind long work waits until it is over.
        if self.at_work() {
            return Ok(());
        }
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
        self.settle_input(ctx, crate::BindingTurn::Interrupted)?;
        if !matches!((event.action, event.button), (1, 1) | (3 | 4, 0)) {
            return Ok(());
        }
        let stay = self.stays.borrow().get(&event.window).cloned();
        let Some(stay) = stay else { return Ok(()) };
        let result = self.pointer_effect(ctx, &stay, event);
        match result {
            Ok(effect) => self.performed(ctx, effect),
            Err(
                Error::Stale
                | Error::Gone
                | Error::Invalid
                | Error::Busy
                | Error::NoSpace
                | Error::Unsupported
                | Error::Closed,
            ) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn pointer_effect(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        event: &pointer::Event,
    ) -> Result<reovim_plugin_vim::Effect, Error> {
        let target = if event.action == 1 {
            Self::pointer_fold(ctx, stay, event)?
        } else {
            None
        };
        let position = self.pointer_position(ctx, stay, event)?;
        if self.vim.borrow().window_page_wanted(event.window)?.is_some() {
            return self.paged_pointer(ctx, stay, event, position);
        }
        if let Some(range) = target {
            self.vim.borrow_mut().fold_pointed(event.window, position, &range)
        } else {
            self.vim.borrow_mut().pointed(
                event.window,
                position,
                event.action == 1,
            )
        }
    }

    fn paged_pointer(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        event: &pointer::Event,
        position: Position,
    ) -> Result<reovim_plugin_vim::Effect, Error> {
        let height = crate::count(stay.surface.region()?.size(ctx)?.rows);
        let prepared = crate::paging::prepare_pointer(
            ctx, stay.draft, stay.h, height, &position,
        )?;
        prepared.validate(ctx, stay.draft, stay.h)?;
        let current = self
            .stays
            .borrow()
            .get(&event.window)
            .cloned()
            .ok_or(Error::Gone)?;
        if !core::ptr::eq(stay, current.as_ref()) {
            return Err(Error::Stale);
        }
        return self.vim.borrow_mut().pointed_page(
            event.window,
            position,
            event.action == 1,
            prepared.page,
        );
    }

    fn pointer_fold(
        mut ctx: &dyn Calls,
        stay: &Stay,
        event: &pointer::Event,
    ) -> Result<Option<reovim_client_api::folds::Closed>, Error> {
        let layout = cell::resolve(ctx, stay.window, "layout")?;
        let h = ctx.open(layout, Rights::READ)?;
        let mut call = pointer_rows::Call(&mut ctx, h);
        let result = fold_target(&mut call, stay, event);
        let closed = ops::close(ctx, h);
        result.and_then(|target| closed.map(|()| target))
    }

    fn pointer_position(
        &self,
        mut ctx: &dyn Calls,
        stay: &Stay,
        event: &pointer::Event,
    ) -> Result<Position, Error> {
        let layout = cell::resolve(ctx, stay.window, "layout")?;
        let rights = if event.action == 3 && event.dx != 0 {
            Rights::READ.union(Rights::WRITE)
        } else {
            Rights::READ
        };
        let h = ctx.open(layout, rights)?;
        let mut result =
            position(&mut pointer_rows::Call(&mut ctx, h), stay, event);
        if event.action != 1 {
            result = result.and_then(|at| self.scroll_settled(ctx, h, at));
        }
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
        && a.dx.signum() == b.dx.signum()
        && a.dy.signum() == b.dy.signum()
}

fn read_event(bytes: &[u8]) -> Result<Option<pointer::Event>, Error> {
    if bytes.is_empty() { Ok(None) } else { decode(bytes).map(Some) }
}

fn append(events: &mut alloc::vec::Vec<pointer::Event>, event: pointer::Event) {
    if let Some(last) = events.last_mut()
        && merge_wheel(last, &event)
    {
        last.dx = last.dx.saturating_add(event.dx);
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
    let stamp = checked_stamp(call, stay, event)?;
    match event.action {
        1 => call.hit(pointer_rows::Hit {
            stamp,
            row: event.row,
            col: event.col,
        }),
        3 if event.dx != 0 => call.pan(pointer_rows::Pan {
            stamp,
            delta: event.dx,
            align: 0,
            vertical: event.dy,
        }),
        3 => call.scroll(pointer_rows::Scroll { stamp, delta: event.dy }),
        4 => call.seek(pointer_rows::Seek {
            stamp,
            row: u64::try_from(event.row).map_err(|_| Error::Invalid)?,
        }),
        _ => Err(Error::Invalid),
    }
}

fn fold_target(
    call: &mut pointer_rows::Call<'_, &dyn Calls>,
    stay: &Stay,
    event: &pointer::Event,
) -> Result<Option<reovim_client_api::folds::Closed>, Error> {
    let stamp = checked_stamp(call, stay, event)?;
    match call.fold(pointer_rows::Hit { stamp, row: event.row, col: event.col })
    {
        Ok(range) => Ok(Some(range)),
        Err(Error::Unsupported) => Ok(None),
        Err(error) => Err(error),
    }
}

fn checked_stamp(
    call: &mut pointer_rows::Call<'_, &dyn Calls>,
    stay: &Stay,
    event: &pointer::Event,
) -> Result<pointer_rows::Stamp, Error> {
    let stamp = call.metrics()?.stamp;
    if stamp.mapping != event.mapping {
        return Err(Error::Stale);
    }
    if stamp.over != stay.draft {
        return Err(Error::Stale);
    }
    Ok(stamp)
}
