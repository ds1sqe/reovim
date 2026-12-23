//! The Host supplies current syntax facts; the engine owns fold policy.

use super::{Vim, progress::Resume};
use core::ops::Range;
use reovim_kernel_interface::{Error, Rd};

impl Vim {
    /// A syntax request for a normal owner turn, fenced by fold incarnation.
    /// The second value is the complete source byte range's exclusive end.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"one\ntwo\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.set("fdm=syntax");
    /// assert_eq!(vim.syntax_fold_request(Rd(1)).unwrap().unwrap().1, 8);
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window or retired Buffer.
    pub fn syntax_fold_request(
        &self,
        window: Rd,
    ) -> Result<Option<(u64, u64)>, Error> {
        let state = self.retained_window(window)?;
        let waiting = state.folds.syntax.as_ref().is_some_and(|s| s.waiting);
        if !waiting || matches!(state.folds.resume, Resume::Deferred) {
            return Ok(None);
        }
        let buffer = self.retained_buffer(state)?;
        Ok(Some((state.folds.generation, buffer.text.len() as u64)))
    }

    /// Supply exact, source-relative syntax intervals for a retained request.
    /// Busy keeps the request. Unsupported serves no folds and reports once.
    /// Other failures remain visible to snapshot readers until text changes.
    ///
    /// ```
    /// use reovim_kernel_interface::{Error, Rd};
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"one\ntwo\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.set("fdm=syntax");
    /// let (epoch, _) = vim.syntax_fold_request(Rd(1)).unwrap().unwrap();
    /// vim.supply_syntax_folds(Rd(1), epoch, Err(Error::Busy)).unwrap();
    /// assert!(vim.folds_pending(Rd(1)).unwrap());
    /// ```
    ///
    /// # Errors
    /// Gone for a retired window; Stale for a changed request incarnation.
    /// Provider errors are retained as fold snapshot failures, not discarded.
    pub fn supply_syntax_folds(
        &mut self,
        window: Rd,
        epoch: u64,
        answer: Result<&[Range<u64>], Error>,
    ) -> Result<(), Error> {
        if self.syntax_fold_request(window)?.map(|v| v.0) != Some(epoch) {
            return Err(Error::Stale);
        }
        let raw =
            self.retained_buffer(self.retained_window(window)?)?.raw.is_some();
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(Error::Gone)?
        };
        let said = state.folds.supplied(answer);
        if raw && said.is_some() {
            self.error(super::NOT_UTF8);
        } else if let Some(message) = said {
            self.error(message);
        }
        Ok(())
    }
}
