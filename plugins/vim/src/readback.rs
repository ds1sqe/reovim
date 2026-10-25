//! Canonical corrections move retained positions without becoming user edits.

use alloc::vec::Vec;
use reovim_kernel_interface::Error;

use crate::{Edit, Vim, minimal_edit};

fn range(text: &str, edit: &Edit) -> Result<core::ops::Range<usize>, Error> {
    let from = usize::try_from(edit.at).map_err(|_| Error::Invalid)?;
    let to = from.checked_add(edit.text.len()).ok_or(Error::Invalid)?;
    if edit.len != edit.text.len() as u64
        || !text.is_char_boundary(from)
        || !text.is_char_boundary(to)
    {
        return Err(Error::Invalid);
    }
    Ok(from..to)
}

fn changes(
    text: &str,
    edits: &[Edit],
) -> Result<Vec<(core::ops::Range<usize>, Edit)>, Error> {
    if edits.len() > 256 {
        return Err(Error::NoSpace);
    }
    let (mut previous, mut total) = (0, 0_usize);
    let mut changes = Vec::new();
    for edit in edits {
        let cut = range(text, edit)?;
        if cut.start < previous {
            return Err(Error::Invalid);
        }
        total = total.checked_add(edit.text.len()).ok_or(Error::NoSpace)?;
        if total > 65_536 {
            return Err(Error::NoSpace);
        }
        previous = cut.end;
        let edit = minimal_edit(cut.start, &text[cut], &edit.text, false);
        changes.push((range(text, &edit)?, edit));
    }
    Ok(changes)
}

fn applied(vim: &mut Vim, (cut, edit): (core::ops::Range<usize>, Edit)) {
    if edit.len == 0 && edit.text.is_empty() {
        return;
    }
    vim.buffer_state.text.replace_range(cut, &edit.text);
    vim.marked(&edit);
}

impl Vim {
    /// Apply bounded canonical overwrite spans without a new edit or undo step.
    /// Validate all UTF-8 boundaries and ranges before changing retained text.
    ///
    /// ```
    /// use reovim_plugin_vim::{Vim, edited};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\n");
    /// vim.loaded_spans(&[edited(1, 1, "C".into(), false)]).unwrap();
    /// assert_eq!(vim.buffer_state.text(), "aC\n");
    /// ```
    ///
    /// # Errors
    /// `Invalid` for lossy text, overlapping or non-overwrite spans, bad
    /// ranges or scalar boundaries; `NoSpace` above 256 spans or 64 KiB.
    pub fn loaded_spans(&mut self, edits: &[Edit]) -> Result<(), Error> {
        if self.buffer_state.lossy {
            return Err(Error::Invalid);
        }
        let changes = changes(&self.buffer_state.text, edits)?;
        for edit in changes {
            applied(self, edit);
        }
        self.resettled();
        Ok(())
    }
}
