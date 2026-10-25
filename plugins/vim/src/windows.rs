//! Window-owned contexts within one Vim session.
//!
//! ```
//! use reovim_kernel_interface::Rd;
//! use reovim_plugin_vim::Vim;
//! let mut vim = Vim::default();
//! vim.opened(Rd(20), None, b"one\ntwo\n", 10, 0, None);
//! vim.bind_window(Rd(1)).unwrap();
//! vim.copy_window(Rd(1), Rd(2)).unwrap();
//! vim.activate_window(Rd(2)).unwrap();
//! assert_eq!(vim.window_view(Rd(1)).unwrap().over, Rd(20));
//! vim.close_window(Rd(1)).unwrap();
//! ```

use crate::{
    BLOCK, Effect, Error, Found, Held, Mode, NONE, Pending, Rd, Vim, window,
};

impl Vim {
    /// Bind the initial active context; see the module's split example.
    ///
    /// # Errors
    /// Returns Invalid for NONE or Busy for a different existing binding.
    pub fn bind_window(&mut self, window: Rd) -> Result<(), Error> {
        if window == NONE {
            return Err(Error::Invalid);
        }
        if self.window_id.is_some_and(|id| id != window) {
            return Err(Error::Busy);
        }
        self.window_id = Some(window);
        Ok(())
    }

    /// Copy window-local state, sharing the Buffer and session; see above.
    ///
    /// # Errors
    /// Returns Gone for an unknown origin, Busy for an occupied identity.
    pub fn copy_window(&mut self, origin: Rd, window: Rd) -> Result<(), Error> {
        if window == NONE {
            return Err(Error::Invalid);
        }
        if self.window_id == Some(window) || self.windows.contains_key(&window)
        {
            return Err(Error::Busy);
        }
        let mut state = if self.window_id == Some(origin) {
            self.window.clone()
        } else {
            self.windows.get(&origin).ok_or(Error::Gone)?.clone()
        };
        if self.window_id == Some(origin) {
            state.position = self.pos_at(state.cursor);
        }
        state.anchor = 0;
        state.to_end = false;
        state.block = None;
        self.windows.insert(window, state);
        Ok(())
    }

    /// End the current input block before host focus handover.
    /// Apply returned edits to the old Buffer before activating another
    /// window. Command-line focus remains captured by its existing owner.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert_eq!(vim.finish_window(), reovim_plugin_vim::Effect::Moved);
    /// ```
    pub fn finish_window(&mut self) -> Effect {
        self.ran(|vim| match vim.mode {
            Mode::Insert => vim.leave_insert(),
            Mode::Replace => vim.leave_replace(),
            Mode::Visual(_) => vim.leave_visual(),
            Mode::Command | Mode::Normal => Effect::Moved,
        })
    }

    /// Select a retained context without reopening a Buffer or Plugin.
    /// See the module example. Insert must first finish through
    /// `finish_window`.
    ///
    /// # Errors
    /// Insert/Command return Busy, unknown windows Gone.
    pub fn activate_window(&mut self, window: Rd) -> Result<(), Error> {
        if self.window_id == Some(window) {
            return Ok(());
        }
        if !self.windows.contains_key(&window) {
            return Err(Error::Gone);
        }
        if matches!(self.mode, Mode::Insert | Mode::Replace | Mode::Command) {
            return Err(Error::Busy);
        }
        if matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
        let next_buffer =
            self.windows.get(&window).and_then(|state| state.buffer);
        if next_buffer != self.window.buffer
            && next_buffer.is_some_and(|rd| !self.buffers.contains_key(&rd))
        {
            return Err(Error::Gone);
        }
        self.window.position = self.pos_at(self.window.cursor);
        let next = self.windows.remove(&window).ok_or(Error::Gone)?;
        let old = core::mem::replace(&mut self.window, next);
        if old.buffer != self.window.buffer {
            self.switch_buffer(old.buffer);
        }
        if let Some(id) = self.window_id.replace(window) {
            self.windows.insert(id, old);
        }
        self.focus_seam();
        self.window.cursor = self.byte_at(self.window.position);
        self.resettled();
        Ok(())
    }

    fn switch_buffer(&mut self, old: Option<Rd>) {
        if let Some(buffer) = old {
            self.buffers
                .insert(buffer, core::mem::take(&mut self.buffer_state));
        }
        self.buffer_state = self
            .window
            .buffer
            .and_then(|rd| self.buffers.remove(&rd))
            .unwrap_or_default();
    }

    fn focus_seam(&mut self) {
        self.pending = Pending::default();
        self.held = Held::default();
        self.resolving = None;
        self.found = Found::default();
        self.found.epoch = self.continuing();
        self.preview = None;
        self.row_wait = None;
        self.row_answer = None;
        self.row_top = None;
        self.row_want = None;
        self.tree_wait = None;
        self.tree_selected = None;
        self.joining = false;
        self.indent = 0;
        self.repeat.record.clear();
        self.repeat.first = false;
    }

    /// Release an inactive context; the module example closes the origin.
    ///
    /// # Errors
    /// Active windows are Busy; unknown identities are Gone.
    pub fn close_window(&mut self, window: Rd) -> Result<(), Error> {
        if self.window_id == Some(window) {
            return Err(Error::Busy);
        }
        self.windows.remove(&window).ok_or(Error::Gone)?;
        Ok(())
    }

    /// Read a passive window without running input or changing modal state.
    /// See the module example.
    ///
    /// # Errors
    /// Unknown contexts/Buffers return Gone.
    pub fn window_view(&self, window: Rd) -> Result<window::View, Error> {
        let state = if self.window_id == Some(window) {
            &self.window
        } else {
            self.windows.get(&window).ok_or(Error::Gone)?
        };
        let buffer = if state.buffer == self.window.buffer {
            &self.buffer_state
        } else {
            self.buffers
                .get(&state.buffer.ok_or(Error::Gone)?)
                .ok_or(Error::Gone)?
        };
        let top = if state.top == 0 {
            0
        } else {
            buffer
                .text
                .match_indices('\n')
                .nth(state.top - 1)
                .map_or(buffer.text.len(), |(at, _)| at + 1)
        };
        let cursor = if self.window_id == Some(window) {
            state.cursor
        } else {
            byte_in_text(&buffer.text, state.position)
        };
        Ok(window::View {
            over: state.buffer.unwrap_or(NONE),
            cursor: cursor as u64,
            top: top as u64,
            shape: BLOCK,
            spans: alloc::vec![],
            status: alloc::string::String::new(),
        })
    }
}

impl Vim {
    pub(super) fn move_windows(&mut self, edit: &crate::Edit) {
        let buffer = self.window.buffer;
        let source = self.window.source;
        let marks = &self.buffer_state.marks;
        for state in self.windows.values_mut() {
            moved_window(state, marks, buffer, source, edit);
        }
    }
}

fn byte_in_text(text: &str, pos: crate::Pos) -> usize {
    let bound = text.len() - usize::from(text.ends_with('\n'));
    let start = if pos.line == 0 {
        0
    } else {
        text.match_indices('\n')
            .nth(pos.line - 1)
            .map_or(bound, |(at, _)| (at + 1).min(bound))
    };
    let line = text[start..].split('\n').next().unwrap_or("");
    let mut column = pos.column.min(line.len());
    while !line.is_char_boundary(column) {
        column -= 1;
    }
    if column == line.len() && column > 0 {
        column = line.char_indices().next_back().map_or(0, |(at, _)| at);
    }
    start + column
}

fn moved_window(
    state: &mut crate::WindowState,
    marks: &crate::Marks,
    buffer: Option<Rd>,
    source: Option<Rd>,
    edit: &crate::Edit,
) {
    if state.buffer == buffer {
        state.position = marks.window_position(state.position, edit);
        state.top = marks
            .window_position(crate::Pos { line: state.top, column: 0 }, edit)
            .line;
    }
    if source.is_some() || state.buffer == buffer {
        marks.window_jumps(&mut state.jumps.list, source, edit);
    }
    if let Some(place) = buffer.and_then(|rd| state.remembered.get_mut(&rd)) {
        place.cursor = marks.window_position(place.cursor, edit);
        place.top = marks
            .window_position(crate::Pos { line: place.top, column: 0 }, edit)
            .line;
    }
}

impl crate::WindowState {
    pub(super) fn forgot(&mut self, draft: Rd, source: Option<Rd>) {
        self.remembered.remove(&draft);
        if let Some(source) = source {
            self.jumps.forget(source);
        }
    }
}
