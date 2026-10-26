//! Only the layout service owns wrapped source-to-screen geometry.

use crate::Editor;
use reovim_client_api::{chrome::rows, draft};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim::RowWant;
use reovim_sdk::{cell, ops};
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
        self.sync(ctx)?;
        let result = self.row_position(ctx, want);
        if matches!(result, Err(Error::Stale | Error::Busy)) {
            return Ok(());
        }
        let position = match result {
            Ok(position) => position,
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
            history::Call(&mut ctx, h).tree()?.head
        } else {
            draft::Call(&mut ctx, h).generation()?
        };
        let window = self.stay()?.window;
        let layout = cell::resolve(ctx, window, "layout")?;
        let h = ctx.open(layout, Rights::READ)?;
        let request = rows::Move {
            over,
            head,
            at: want.at as u64,
            delta: want.delta,
            want: want.want.into_iter().collect(),
        };
        let result = rows::Call(&mut ctx, h).advance(request);
        let _ = ops::close(ctx, h);
        result
    }
}
