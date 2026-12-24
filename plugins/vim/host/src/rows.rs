//! Only the layout service owns wrapped source-to-screen geometry.

use crate::Editor;
use crate::reload::Place;
use reovim_client_api::windows::pointer_rows;
use reovim_client_api::{chrome::rows, draft, window::View};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_plugin_vim::{RowWant, Scroll};
use reovim_sdk::{cell, decode, ops};
use reovim_text_api::history;

impl Editor {
    pub(super) fn row_waited(
        &self,
        ctx: &dyn Calls,
        want: &RowWant,
    ) -> Result<bool, Error> {
        if self.stay()?.reads.get() >= crate::READS {
            return Ok(false);
        }
        self.row_read(ctx, want)?;
        self.tail();
        Ok(true)
    }

    pub(super) fn row_read(
        &self,
        ctx: &dyn Calls,
        want: &RowWant,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        let reads = stay.reads.get();
        if reads >= crate::READS {
            return Ok(());
        }
        stay.reads.set(reads + 1);
        self.sent_or_kept(ctx, Place::Active)?;
        let result = self.row_position(ctx, want);
        if matches!(result, Err(Error::Stale | Error::Busy)) {
            return Ok(());
        }
        let position = match result {
            Ok(position) => position,
            Err(Error::NoSpace) if self.vim.borrow().is_paged() => {
                self.vim.borrow_mut().interrupted();
                self.fails("Screen-row target is outside the resident page");
                return Ok(());
            }
            Err(error) => {
                self.vim.borrow_mut().interrupted();
                self.fails("Screen-row mapping unavailable");
                return Err(error);
            }
        };
        let effect = self.vim.borrow_mut().row_found(want.epoch, position);
        self.performed(ctx, effect)
    }

    fn row_position(
        &self,
        mut ctx: &dyn Calls,
        want: &RowWant,
    ) -> Result<rows::Position, Error> {
        let over = self.vim.borrow().buffer().ok_or(Error::Gone)?;
        let h = self.handle()?;
        let head = if ops::info(ctx, over)?.apis.contains(&history::hash()) {
            history::Call(&mut ctx, h).current()?.head
        } else {
            draft::Call(&mut ctx, h).generation()?
        };
        let window = self.stay()?.window;
        if want.scroll.is_some() && !self.painted(ctx, window)? {
            return Err(Error::Stale);
        }
        let layout = cell::resolve(ctx, window, "layout")?;
        let rights = if matches!(
            want.scroll,
            Some(Scroll::Side | Scroll::Start | Scroll::End)
        ) {
            Rights::READ.union(Rights::WRITE)
        } else {
            Rights::READ
        };
        let h = ctx.open(layout, rights)?;
        let request = rows::Move {
            over,
            head,
            at: (want.at + self.vim.borrow().origin()) as u64,
            delta: want.delta,
            want: want.want.into_iter().collect(),
        };
        let result = match want.scroll {
            Some(kind) => scroll_position(ctx, h, request, kind)
                .and_then(|position| self.scroll_settled(ctx, h, position)),
            None => self.row_advanced(&mut rows::Call(&mut ctx, h), request),
        };
        let _ = ops::close(ctx, h);
        result
    }

    /// Tell the drawer the top a scroll found, and the Vim where its cursor
    /// may be under it.
    pub(super) fn scroll_settled(
        &self,
        mut ctx: &dyn Calls,
        h: Handle,
        position: rows::Position,
    ) -> Result<rows::Position, Error> {
        let room = pointer_rows::Call(&mut ctx, h).settle(position.top)?;
        let (first, last) = (crate::count(room.from), crate::count(room.till));
        self.vim.borrow_mut().scroll_room(first, last);
        Ok(position)
    }

    /// Where `request` lands. The text ended before it when one row less
    /// lands there too.
    fn row_advanced(
        &self,
        call: &mut rows::Call<'_, &dyn Calls>,
        mut request: rows::Move,
    ) -> Result<rows::Position, Error> {
        let position = call.advance(request.clone())?;
        let many = request.delta.unsigned_abs() > 1;
        request.delta -= request.delta.signum();
        if many && call.advance(request)?.cursor == position.cursor {
            self.vim.borrow_mut().row_short();
        }
        Ok(position)
    }

    /// Whether the last frame shows what a scroll starts from. The
    /// layout scrolls what it painted, and a macro, a `.` or quick
    /// typing moves the cursor and the top before the next frame.
    fn painted(&self, ctx: &dyn Calls, window: Rd) -> Result<bool, Error> {
        let rd = cell::resolve(ctx, window, "current")?;
        let Ok(seen) = decode::<View>(&ops::bytes(ctx, rd)?) else {
            return Ok(false);
        };
        let rows = self.sized(ctx)?;
        let now = self.vim.borrow_mut().view(rows);
        Ok(now.top == seen.top && now.cursor == seen.cursor)
    }
}

fn scroll_position(
    mut ctx: &dyn Calls,
    h: Handle,
    mut request: rows::Move,
    kind: Scroll,
) -> Result<rows::Position, Error> {
    if matches!(kind, Scroll::Align | Scroll::Bottom(_)) {
        let cursor = request.at;
        request.want = alloc::vec![0];
        if let Scroll::Bottom(margin) = kind {
            let delta = request.delta;
            request.delta =
                i64::try_from(margin).map_err(|_| Error::Invalid)?;
            request.at =
                rows::Call(&mut ctx, h).advance(request.clone())?.cursor;
            request.delta = delta;
        }
        let mut position = rows::Call(&mut ctx, h).advance(request)?;
        position.top = position.cursor;
        position.cursor = cursor;
        return Ok(position);
    }
    let metrics = pointer_rows::Call(&mut ctx, h).metrics()?;
    if matches!(kind, Scroll::Side | Scroll::Start | Scroll::End) {
        if metrics.stamp.over != request.over
            || metrics.stamp.head != request.head
        {
            return Err(Error::Stale);
        }
        let align = match kind {
            Scroll::Start => 1,
            Scroll::End => 2,
            _ => 0,
        };
        return pointer_rows::Call(&mut ctx, h).pan(pointer_rows::Pan {
            stamp: metrics.stamp,
            delta: request.delta,
            align,
            vertical: 0,
        });
    }
    let landed = if kind == Scroll::Half {
        let mut call = rows::Call(&mut ctx, h);
        let landed = call.advance(request.clone())?;
        request.delta = half_distance(&mut call, &request, landed.cursor)?;
        Some(landed)
    } else {
        None
    };
    let mut position =
        pointer_rows::Call(&mut ctx, h).scroll(pointer_rows::Scroll {
            stamp: metrics.stamp,
            delta: request.delta,
        })?;
    if kind == Scroll::Page && request.delta > 0 {
        page_end(&mut rows::Call(&mut ctx, h), &request, &mut position)?;
    }
    if let Some(landed) = landed {
        position.cursor = if request.delta < 0 {
            position.cursor.min(landed.cursor)
        } else {
            position.cursor.max(landed.cursor)
        };
    }
    Ok(position)
}

fn half_distance(
    call: &mut rows::Call<'_, &dyn Calls>,
    request: &rows::Move,
    landed: u64,
) -> Result<i64, Error> {
    if landed == request.at {
        return Ok(0);
    }
    let sign = request.delta.signum();
    let mut step = request.clone();
    let mut low = 0;
    let mut high = request.delta.unsigned_abs();
    while low < high {
        let middle = low + (high - low) / 2;
        step.delta =
            sign * i64::try_from(middle).map_err(|_| Error::Invalid)?;
        if call.advance(step.clone())?.cursor == landed {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Ok(sign * i64::try_from(low).map_err(|_| Error::Invalid)?)
}

fn page_end(
    call: &mut rows::Call<'_, &dyn Calls>,
    request: &rows::Move,
    position: &mut rows::Position,
) -> Result<(), Error> {
    let mut step = request.clone();
    step.at = position.top;
    step.want = alloc::vec![0];
    step.delta = 1;
    let next = call.advance(step.clone())?.cursor;
    step.delta = 2;
    let end = call.advance(step)?.cursor;
    if next == end {
        position.top = end;
        position.cursor = position.cursor.max(end);
    }
    Ok(())
}
