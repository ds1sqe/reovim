//! Fold commands share the retained candidates and per-window overrides.

use super::{Candidate, Closed, Effect, Error, State, Vim};
use crate::Mode;
use reovim_client_api::folds::Fold;
use reovim_kernel_interface::Rd;

impl State {
    fn level(&mut self, level: u64) -> Result<(), Error> {
        if self.generation == u64::MAX {
            return Err(Error::NoSpace);
        }
        if let Some(error) = self.fault {
            return Err(error);
        }
        if self.pending() {
            self.closed.clear();
            self.candidates.clear();
            self.unseen = None;
            self.bump();
            return Ok(());
        }
        self.closed = self
            .candidates
            .iter()
            .filter(|v| v.depth as u64 > level)
            .cloned()
            .collect();
        self.bump();
        Ok(())
    }

    /// Whether the text is one that has no folds for its size.
    pub(crate) const fn left_out(&self) -> bool {
        self.fault.is_some()
    }

    /// The nearest first or last line, other than `line`, of the open
    /// folds around it.
    fn edge(&self, line: u64, end: bool) -> Option<u64> {
        let edges = self
            .candidates
            .iter()
            .filter(|v| v.boundary(true) <= line && line <= v.boundary(false))
            .filter(|v| !self.closed.contains(v) && self.visible(&v.range))
            .map(|v| v.boundary(!end))
            .filter(|edge| *edge != line);
        if end { edges.min() } else { edges.max() }
    }

    fn visible(&self, range: &Closed) -> bool {
        !self.closed.iter().any(|v| {
            v.range != *range
                && v.range.from <= range.from
                && v.range.to >= range.to
        })
    }
}

impl Vim {
    pub(crate) fn fold_level(&mut self, value: u64) -> bool {
        if self.window.view_options.foldlevel == value {
            return true;
        }
        if self.window.folds.level(value).is_err() {
            return false;
        }
        self.window.view_options.foldlevel = value;
        self.window.row_top = None;
        self.row_want = None;
        true
    }

    pub(crate) fn fold_control(&mut self, key: char, count: usize) -> Effect {
        if self.buffer_state.raw.is_some() {
            return self.error(super::NOT_UTF8);
        }
        if matches!(key, 'R' | 'M') {
            self.keep_want = self.window.want == usize::MAX;
            return self.fold_all(key == 'R');
        }
        // `zj` and `zk` go to a line's first column, and no key below
        // changes the wanted one.
        self.keep_want = true;
        if self.window.folds.pending() {
            return self.fold_refused(Error::Busy);
        }
        if matches!(key, 'j' | 'k') {
            return self.fold_boundary(key == 'j', count);
        }
        if key == 'v' {
            return self.fold_reveal();
        }
        // An operator, as in nvim: every line selected, and no count.
        let every = matches!(key, 'O' | 'C');
        if let ('o' | 'c' | 'O' | 'C', Mode::Visual(kind)) = (key, self.mode) {
            let lines = self.left_lines(kind);
            let count = (!every).then_some(1);
            let effect =
                self.fold_command(lines, matches!(key, 'c' | 'C'), count);
            // The cursor is at the start of a closed fold.
            self.keep_want = !self.in_fold(self.window.cursor);
            return effect;
        }
        let at = self.fold_byte(self.window.cursor);
        let closed = self.window.folds.covering(at).is_some();
        let close = matches!(key, 'c' | 'C') || key == 'a' && !closed;
        self.fold_command((at, at), close, (!every).then_some(count))
    }

    /// `[z` and `]z`: the first or the last line of the open fold the
    /// cursor is in, and from there of the one around it.
    pub(crate) fn seek_fold_edge(&mut self, end: bool, count: usize) -> Effect {
        if self.buffer_state.raw.is_some() {
            return self.error(super::NOT_UTF8);
        }
        self.keep_want = true;
        let window = &mut self.window;
        window.folds.prepare(&self.buffer_state.text, &window.view_options);
        let state = &self.window.folds;
        if state.pending() {
            return self.fold_refused(Error::Busy);
        }
        if state.fault.is_some() {
            return self.fold_refused(Error::NoSpace);
        }
        let from = self.pos_at(self.window.cursor).line as u64;
        let edges = core::iter::successors(state.edge(from, end), |v| {
            state.edge(*v, end)
        });
        let Some(line) = edges.take(count).last() else {
            return self.declined();
        };
        self.set_previous();
        self.window.cursor =
            self.byte_at(crate::Pos { line: crate::counted(line), column: 0 });
        self.window.row_top = None;
        Effect::Moved
    }

    fn fold_all(&mut self, open: bool) -> Effect {
        let level = if open && self.window.folds.pending() {
            super::MAX_FOLDS as u64
        } else if open {
            self.window
                .folds
                .candidates
                .iter()
                .map(|v| v.depth as u64)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        if let Err(error) = self.window.folds.level(level) {
            return self.fold_refused(error);
        }
        self.window.folds.reveal = false;
        self.window.view_options.foldlevel = level;
        self.window.row_top = None;
        self.row_want = None;
        Effect::Moved
    }

    pub(super) fn fold_reveal(&mut self) -> Effect {
        let at = self.fold_byte(self.window.cursor) as u64;
        let state = &mut self.window.folds;
        if state.generation == u64::MAX || state.fault.is_some() {
            return self.fold_refused(Error::NoSpace);
        }
        state.closed.retain(|v| !(v.range.from <= at && at < v.range.to));
        state.bump();
        self.window.row_top = None;
        self.row_want = None;
        Effect::Moved
    }

    fn fold_boundary(&mut self, next: bool, count: usize) -> Effect {
        let state = &self.window.folds;
        if state.fault.is_some() {
            return self.fold_refused(Error::NoSpace);
        }
        let line = self.pos_at(self.window.cursor).line as u64;
        let mut lines: alloc::vec::Vec<_> = state
            .candidates
            .iter()
            .filter(|v| state.visible(&v.range))
            .map(|v| v.boundary(next))
            .filter(|l| if next { *l > line } else { *l < line })
            .collect();
        lines.sort_unstable();
        lines.dedup();
        if !next {
            lines.reverse();
        }
        let Some(target) = lines
            .get(count.saturating_sub(1))
            .or_else(|| lines.last())
            .copied()
        else {
            return self.declined();
        };
        self.window.cursor = self
            .byte_at(crate::Pos { line: crate::counted(target), column: 0 });
        self.window.row_top = None;
        Effect::Moved
    }

    /// Retained candidates intersecting a viewport, without parsing.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert!(vim.fold_candidates(Rd(1), 0, 0).unwrap().is_empty());
    /// ```
    ///
    /// # Errors
    /// The same window, UTF-8 viewport and source bounds as `closed_folds`.
    pub fn fold_candidates(
        &self,
        window: Rd,
        from: u64,
        to: u64,
    ) -> Result<alloc::vec::Vec<Fold>, Error> {
        self.closed_folds(window, from, to)?;
        let state = &self.retained_window(window)?.folds;
        if state.pending() {
            return Err(Error::Busy);
        }
        if state.fault.is_some() {
            return Ok(alloc::vec::Vec::new());
        }
        Ok(state
            .candidates
            .iter()
            .filter(|v| {
                v.range.from < to && v.range.to > from
                    || from == to && v.range.from <= from && from < v.range.to
            })
            .map(|v| Fold {
                range: v.range.clone(),
                level: v.depth as u64,
                closed: state.closed.contains(v),
            })
            .collect())
    }

    /// Toggle the exact painted candidate and place the cursor at its header.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"a {{{\nb }}}\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// let fold = vim.fold_candidates(Rd(1), 0, 12).unwrap().remove(0);
    /// let position = reovim_client_api::chrome::rows::Position {
    ///     cursor: 0, top: 0, want: 0,
    /// };
    /// vim.fold_pointed(Rd(1), position, &fold.range).unwrap();
    /// assert!(!vim.window_folds(Rd(1)).unwrap().1.is_empty());
    /// ```
    ///
    /// # Errors
    /// Stale for a retired candidate; `NoSpace` at generation exhaustion.
    /// Other refusals match `pointed`, and do not toggle the fold.
    pub fn fold_pointed(
        &mut self,
        window: Rd,
        mut position: reovim_client_api::chrome::rows::Position,
        range: &Closed,
    ) -> Result<Effect, Error> {
        let state = &self.retained_window(window)?.folds;
        if state.generation == u64::MAX {
            return Err(Error::NoSpace);
        }
        let found = state.candidates.iter().position(|v| v.range == *range);
        let found = found.ok_or(Error::Stale)?;
        position.cursor = range.from;
        position.want = 0;
        // Leaving an insert may take an indent, and move the folds.
        let effect = self.pointed(window, position, true)?;
        let state = if self.window_id == Some(window) {
            &mut self.window
        } else {
            self.windows.get_mut(&window).ok_or(Error::Gone)?
        };
        let candidate = state.folds.candidates.get(found).cloned();
        let candidate = candidate.ok_or(Error::Stale)?;
        if state.folds.closed.contains(&candidate) {
            state.folds.closed.retain(|v| v != &candidate);
        } else {
            state.folds.closed.push(candidate);
        }
        state
            .folds
            .closed
            .sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
        state.folds.bump();
        state.row_top = None;
        let edits = matches!(effect, Effect::Edits(_));
        Ok(if edits { effect } else { Effect::Moved })
    }
}

impl Candidate {
    const fn boundary(&self, next: bool) -> u64 {
        if next {
            self.range.line
        } else {
            self.range.line + self.range.lines - 1
        }
    }
}
