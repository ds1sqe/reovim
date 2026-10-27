//! Only normal owner frames query the synchronized draft syntax child.

use alloc::vec::Vec;
use core::ops::Range;
use reovim_client_api::draft;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;
use reovim_syntax_api::view;

use crate::{Editor, Stay};

impl Editor {
    pub(super) fn supply_fold_frame(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<(), Error> {
        let request = self.vim.borrow().syntax_fold_request(stay.window)?;
        let Some((epoch, end)) = request else { return Ok(()) };
        let content = draft::Call(&mut &*ctx, stay.h).generation()?;
        let answer = syntax(ctx, stay, end);
        let current = draft::Call(&mut &*ctx, stay.h).generation()?;
        let answer = if content == current && current == stay.fold_content.get()
        {
            answer
        } else {
            Err(Error::Stale)
        };
        self.vim.borrow_mut().supply_syntax_folds(
            stay.window,
            epoch,
            answer.as_deref().map_err(|e| *e),
        )
    }
}

fn syntax(
    mut ctx: &dyn Calls,
    stay: &Stay,
    end: u64,
) -> Result<Vec<Range<u64>>, Error> {
    let rd = match ops::lookup(ctx, stay.draft, "syntax") {
        Err(Error::Invalid | Error::Gone | Error::Unsupported) => {
            return Err(Error::Unsupported);
        }
        answer => answer?,
    };
    let h = ctx.open(rd, Rights::READ)?;
    let answer =
        view::Call(&mut ctx, h).folds(view::Range { from: 0, to: end });
    let closed = ops::close(ctx, h);
    let answer = answer?;
    closed?;
    answer.items.iter().map(interval).collect()
}

fn interval(fold: &view::Fold) -> Result<Range<u64>, Error> {
    let end = fold.at.checked_add(fold.len).ok_or(Error::Invalid)?;
    Ok(fold.at..end)
}
