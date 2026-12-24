//! Only canonical spans are read back after a successful draft flush.

use crate::{Editor, draft};
use reovim_kernel_interface::{Calls, Error};
use reovim_sdk::ops;
use reovim_text_api::history;

impl Editor {
    /// The number of the state the Buffer is at, for an undo to find
    /// the place of the change that made it, once nothing is under way.
    pub(super) fn count_state(
        &self,
        ctx: &dyn Calls,
        status: &draft::Status,
    ) -> Result<(), Error> {
        let under_way = status.pending || status.uncertain;
        if under_way
            || !self.stay()?.modifiable
            || !self.vim.borrow().waits_number()
        {
            return Ok(());
        }
        let head = self.head(ctx)?;
        self.vim.borrow_mut().numbered(head);
        Ok(())
    }

    /// The draft read whole into the engine: what a flush that moved
    /// the bytes and a walk of the history both end with.
    pub(super) fn reloaded(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.pair_clear(ctx);
        if self.page_reload(ctx)? {
            return Ok(());
        }
        let bytes = ops::whole(ctx, self.handle()?)?;
        let edit = self.vim.borrow_mut().loaded_edit(&bytes);
        if let Some(edit) = edit {
            self.repl_moved(&edit);
        }
        Ok(())
    }

    pub(super) fn head(&self, mut ctx: &dyn Calls) -> Result<u64, Error> {
        let now = history::Call(&mut ctx, self.handle()?).current()?;
        Ok(now.head)
    }

    pub(super) fn canonical(
        &self,
        mut ctx: &dyn Calls,
        h: reovim_kernel_interface::Handle,
        before: u64,
        after: u64,
    ) -> Result<(), Error> {
        let change =
            reovim_text_api::readback::Call(&mut ctx, h).changed(before)?;
        if change.revision != after
            || change.length != self.vim.borrow().logical_length() as u64
        {
            return Err(Error::Stale);
        }
        let origin = self.vim.borrow().origin() as u64;
        let edits: alloc::vec::Vec<_> = change
            .edits
            .into_iter()
            .map(|patch| {
                Ok(reovim_plugin_vim::Edit {
                    at: patch.at.checked_sub(origin).ok_or(Error::Stale)?,
                    len: patch.text.len() as u64,
                    text: patch.text,
                    join: false,
                })
            })
            .collect::<Result<_, Error>>()?;
        self.vim.borrow_mut().loaded_spans(&edits)
    }
}
