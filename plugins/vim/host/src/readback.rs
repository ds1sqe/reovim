//! Only canonical spans are read back after a successful draft flush.

use crate::Editor;
use reovim_kernel_interface::{Calls, Error};

impl Editor {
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
