//! Normal owner turns advance discovery; snapshot reads never do.

use super::{Candidate, State, Vim, indent};
use crate::Edit;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::Values;
use reovim_kernel_interface::{Error, Rd};

pub const LEFT_OUT: &str = "No folds: the text is too large or has too many";

/// Work performed by one normal fold-preparation turn.
/// Counters cover byte classification, retained-index operations and queries;
/// ordinary Buffer edits and anchor maintenance remain in their edit path.
///
/// ```
/// let step = reovim_plugin_vim::FoldStep::default();
/// assert_eq!(step.units, 0);
/// assert!(!step.pending);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FoldStep {
    /// At most 4096 classification/index operations in this turn.
    pub units: usize,
    /// At most 64 KiB of source bytes classified in this turn.
    pub bytes: usize,
    /// At most 128 retained-index queries in this turn.
    pub queries: usize,
    /// Further normal owner turns are needed.
    pub pending: bool,
    /// This turn explicitly disabled an oversized line index.
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Resume {
    #[default]
    None,
    Next,
    Deferred,
}

impl State {
    pub(super) fn pending(&self) -> bool {
        self.work.is_some()
            || !matches!(self.resume, Resume::None)
            || self.syntax.as_ref().is_some_and(super::syntax::Source::pending)
    }

    pub(super) const fn proven_open(&self, level: u64) -> bool {
        let maximum = if self.syntax.is_some() { super::MAX_FOLDS } else { 20 };
        level >= maximum as u64 && self.closed.is_empty()
    }

    pub(crate) fn pause(&mut self) {
        if !self.pending() {
            return;
        }
        self.work = None;
        self.index = None;
        self.resume = Resume::None;
        self.syntax = None;
        self.prepared = false;
    }

    pub(super) fn select(&mut self, text: &str, values: &Values, clear: bool) {
        if clear {
            self.closed.clear();
            self.candidates.clear();
        }
        self.index = None;
        self.work = None;
        self.resume = Resume::None;
        self.syntax = None;
        self.prepared = false;
        self.fault = None;
        self.prepare(text, values);
    }

    pub(super) fn start_indent(
        &mut self,
        text: &str,
        values: &Values,
        edit: Option<&Edit>,
    ) {
        self.resume = Resume::None;
        self.fault = None;
        if text.len() > super::MAX_BYTES {
            self.fault = Some(Error::NoSpace);
            self.work = None;
            self.index = None;
            return;
        }
        self.work = Some(indent::Work::new(
            self.index.take(),
            text,
            edit,
            values,
            self.candidates.clone(),
        ));
    }

    pub(super) fn advance(&mut self, text: &str, values: &Values) -> FoldStep {
        if matches!(self.resume, Resume::Deferred) {
            self.resume = Resume::Next;
            return FoldStep { pending: true, ..FoldStep::default() };
        }
        if matches!(self.resume, Resume::Next) {
            self.start_indent(text, values, None);
        }
        let Some(mut work) = self.work.take() else {
            return FoldStep::default();
        };
        let spent = match indent::advance(&mut work, text) {
            Ok(spent) => spent,
            Err((error, spent)) => {
                self.fault = Some(error);
                self.index = None;
                self.bump();
                return FoldStep {
                    units: spent.units,
                    bytes: spent.bytes,
                    queries: spent.queries,
                    pending: false,
                    disabled: false,
                };
            }
        };
        let mut step = FoldStep {
            units: spent.units,
            bytes: spent.bytes,
            queries: spent.queries,
            pending: !work.done(),
            disabled: false,
        };
        if work.disabled() {
            step.disabled = !self.reported;
            self.reported = true;
            self.closed.clear();
            self.candidates.clear();
            self.index = None;
            self.bump();
            return step;
        }
        if !work.done() {
            self.work = Some(work);
            return step;
        }
        let (index, candidates) = work.finish();
        self.closed = retained(self, &candidates, values.foldlevel);
        self.candidates = candidates;
        self.index = Some(index);
        self.bump();
        step
    }
}

pub(super) fn retained(
    state: &State,
    candidates: &[Candidate],
    level: u64,
) -> Vec<Candidate> {
    candidates
        .iter()
        .filter(|new| {
            state.closed.iter().any(|old| identity(old, new, candidates))
                || new.depth as u64 > level
                    && !state
                        .candidates
                        .iter()
                        .any(|old| identity(old, new, candidates))
        })
        .cloned()
        .collect()
}

fn identity(
    old: &Candidate,
    new: &Candidate,
    candidates: &[Candidate],
) -> bool {
    if old.range.from != new.range.from {
        return false;
    }
    if old.range.to == new.range.to {
        return true;
    }
    // Depth can name a different fold after levels shift at one header.
    old.depth == new.depth
        && !candidates.iter().any(|candidate| {
            candidate.range.from == old.range.from
                && candidate.range.to == old.range.to
        })
}

impl Vim {
    pub(crate) fn fold_settings_changed(&mut self, clear: bool) {
        self.window.folds.select(
            &self.buffer_state.text,
            &self.window.view_options,
            clear,
        );
        self.window.row_top = None;
        self.reflowed();
    }

    /// Advance a window's fold preparation in one bounded owner turn.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"root\n  one\n  two\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.set("sw=2 foldmethod=indent");
    /// assert!(!vim.advance_folds(Rd(1)).unwrap().pending);
    /// ```
    ///
    /// # Errors
    /// Gone for a retired window or Buffer. A discovery failure leaves the
    /// window without folds; this operation never publishes a partial set.
    pub fn advance_folds(&mut self, window: Rd) -> Result<FoldStep, Error> {
        let buffer = self.retained_window(window)?.buffer.ok_or(Error::Gone)?;
        let source = if Some(buffer) == self.window.buffer {
            &self.buffer_state.text
        } else {
            &self.buffers.get(&buffer).ok_or(Error::Gone)?.text
        };
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(Error::Gone)?
        };
        let syntax = state.view_options.foldmethod == "syntax";
        let (step, dropped) = if syntax {
            state.folds.advance_syntax(source, state.view_options.foldlevel)
        } else {
            (state.folds.advance(source, &state.view_options), None)
        };
        let refused = state.folds.fault.filter(|_| syntax);
        state.folds.reported |= refused.is_some();
        if let Some(dropped) = dropped {
            self.error(&alloc::format!(
                "Dropped {dropped} crossing syntax fold candidates"
            ));
        }
        if let Some(error) = refused {
            self.error(super::syntax::refusal(error));
        }
        if step.disabled {
            self.error("file too large for indent folds");
        }
        if !step.pending
            && self.window_id == Some(window)
            && core::mem::take(&mut self.window.folds.reveal)
        {
            self.open_fold();
            self.window.want = self.wanted();
        }
        Ok(step)
    }

    /// Say, once for a window's text, that it is shown without folds
    /// because a scan for them was refused.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// let text = "{{{\n\n}}}\n".repeat(4097);
    /// vim.opened(Rd(20), None, text.as_bytes(), 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.say_folds_left_out(Rd(1)).unwrap();
    /// assert!(vim.saying().starts_with("No folds"));
    /// vim.say_folds_left_out(Rd(1)).unwrap();
    /// assert_eq!(vim.saying(), "");
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn say_folds_left_out(&mut self, window: Rd) -> Result<(), Error> {
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(Error::Gone)?
        };
        if state.folds.fault.is_some() && !state.folds.reported {
            state.folds.reported = true;
            self.noted(4, LEFT_OUT.into());
        }
        Ok(())
    }

    /// Whether a retained window needs normal preparation turns.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.folds_pending(Rd(1)), Ok(false));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn folds_pending(&self, window: Rd) -> Result<bool, Error> {
        let state = self.retained_window(window)?;
        Ok(self.retained_buffer(state)?.paging.is_none()
            && state.folds.pending())
    }

    /// Whether source rows are provably open during preparation.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.folds_proven_open(Rd(1)), Ok(true));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn folds_proven_open(&self, window: Rd) -> Result<bool, Error> {
        let state = self.retained_window(window)?;
        Ok(state.folds.proven_open(state.view_options.foldlevel))
    }

    /// Cancel an incarnation and restart on the next normal owner turn.
    /// The Host consumes the cancelled command chain before calling this.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.cancel_folds(Rd(1)), Ok(()));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn cancel_folds(&mut self, window: Rd) -> Result<(), Error> {
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(Error::Gone)?
        };
        if !state.folds.pending() {
            return Ok(());
        }
        state.folds.work = None;
        state.folds.index = None;
        if let Some(source) = state.folds.syntax.as_mut() {
            source.work = None;
            source.waiting = true;
        }
        state.folds.resume = Resume::Deferred;
        state.folds.bump();
        Ok(())
    }
}
