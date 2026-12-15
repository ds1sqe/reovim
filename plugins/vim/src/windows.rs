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

/// Inputs for a new passive window context. The Buffer is shared by rd.
///
/// ```
/// use reovim_kernel_interface::Rd;
/// use reovim_plugin_vim::windows::WindowStart;
/// let start = WindowStart {
///     window: Rd(1), origin: None, buffer: Rd(20), source: None,
///     bytes: b"hello\n", rows: 10, line: 0,
/// };
/// assert_eq!(start.buffer, Rd(20));
/// ```
#[derive(Clone, Copy)]
pub struct WindowStart<'a> {
    /// The new Client window identity.
    pub window: Rd,
    /// A window whose local view/options are copied, or defaults.
    pub origin: Option<Rd>,
    /// The shared Client draft identity.
    pub buffer: Rd,
    /// The draft's source identity, absent for an unnamed Buffer.
    pub source: Option<Rd>,
    /// The draft bytes at attachment time; never another authority.
    pub bytes: &'a [u8],
    /// The allocated row count.
    pub rows: usize,
    /// A one-based opening line, or zero for remembered/default position.
    pub line: u64,
}

/// An opaque active-window checkpoint for a prepared host rebind.
/// Buffer contents remain in the shared cache; this saves local view state.
/// See [`Vim::checkpoint_window`] for its use.
pub struct WindowCheckpoint {
    id: Option<Rd>,
    state: crate::WindowState,
    mode: Mode,
}

/// Positions and optional foreign source identities in jump order.
pub type JumpPlaces = alloc::vec::Vec<(crate::Pos, Option<Rd>)>;

impl Vim {
    /// The window fold generation, including a refused source snapshot.
    /// Hosts use it to publish Modify without copying the closed intervals.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.window_fold_generation(Rd(1)), Ok(0));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window.
    pub fn window_fold_generation(&self, window: Rd) -> Result<u64, Error> {
        Ok(self.retained_window(window)?.folds.generation)
    }

    /// Read the retained closed intervals intersecting a source viewport.
    /// The window identity and generation come from `window_folds`.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert!(vim.closed_folds(Rd(1), 0, 0).unwrap().is_empty());
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window/Buffer, Invalid for a malformed UTF-8
    /// viewport, `NoSpace` if the retained source exceeded its bound.
    pub fn closed_folds(
        &self,
        window: Rd,
        from: u64,
        to: u64,
    ) -> Result<alloc::vec::Vec<reovim_client_api::folds::Closed>, Error> {
        let buffer = self.retained_buffer(self.retained_window(window)?)?;
        if buffer.paging.is_some() {
            return Err(Error::Unsupported);
        }
        let start = usize::try_from(from).map_err(|_| Error::Invalid)?;
        let end = usize::try_from(to).map_err(|_| Error::Invalid)?;
        if start > end
            || buffer.lossy
            || !buffer.text.is_char_boundary(start)
            || !buffer.text.is_char_boundary(end)
        {
            return Err(Error::Invalid);
        }
        let (_, folds) = self.window_folds(window)?;
        Ok(folds
            .into_iter()
            .filter(|fold| {
                fold.from < to && fold.to > from
                    || from == to && fold.from <= from && from < fold.to
            })
            .collect())
    }

    /// Reconcile a retained window's shared Buffer before passive reads.
    /// Positions and fold anchors follow the same edit as active reloads.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"one\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.refresh_window(Rd(1), b"two\n").unwrap();
    /// assert_eq!(vim.text(), "two\n");
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window or retired Buffer.
    pub fn refresh_window(
        &mut self,
        window: Rd,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let state = self.retained_window(window)?;
        let buffer = state.buffer.ok_or(Error::Gone)?;
        let source = state.source;
        if self.window.buffer == Some(buffer) {
            self.loaded(bytes);
            return Ok(());
        }
        let mut state = self.buffers.remove(&buffer).ok_or(Error::Gone)?;
        let text = alloc::string::String::from_utf8_lossy(bytes);
        state.lossy = matches!(text, alloc::borrow::Cow::Owned(_));
        if state.text != text {
            refresh_buffer(self, buffer, source, &mut state, &text);
        }
        self.buffers.insert(buffer, state);
        Ok(())
    }

    /// The position at the fixed end of a live selection.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"one\ntwo\n");
    /// vim.goto("1-2");
    /// assert_eq!(vim.visual_anchor().unwrap().line, 1);
    /// ```
    #[must_use]
    pub fn visual_anchor(&self) -> Option<crate::Pos> {
        let mode = match self.mode {
            Mode::Command if self.preview.is_some() => self.prompt.before,
            mode => mode,
        };
        matches!(mode, Mode::Visual(_)).then(|| self.pos_at(self.window.anchor))
    }

    /// Where the active `/` or `?` search started, before its preview.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"one\ntwo\n");
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('/'), origin::FED, &press));
    /// assert_eq!(vim.search_origin().unwrap().line, 0);
    /// ```
    #[must_use]
    pub fn search_origin(&self) -> Option<crate::Pos> {
        self.preview.map(|p| self.pos_at(self.inside(p.cursor)))
    }

    /// Refresh a listing whose provider has relocated the cursor,
    /// selection and search origin by entry. Rows are zero-based.
    /// Keep the window passive if it does not have focus.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"b\n", 10, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.refresh_rows(Rd(1), b"a\nb\n", 1, None, None).unwrap();
    /// assert_eq!(vim.position(), (1, 0));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown window or retired Buffer.
    pub fn refresh_rows(
        &mut self,
        window: Rd,
        bytes: &[u8],
        row: usize,
        anchor: Option<crate::Pos>,
        origin: Option<crate::Pos>,
    ) -> Result<(), Error> {
        let mut cursor = self.retained_position(window)?;
        cursor.line = row;
        self.refresh_window(window, bytes)?;
        if self.window_id != Some(window) {
            let state = self.windows.get_mut(&window).ok_or(Error::Gone)?;
            state.position = cursor;
            return Ok(());
        }
        self.window.cursor = self.byte_at(cursor);
        if let Some(pos) = anchor {
            self.window.anchor = self.byte_at(pos);
        }
        let origin = origin.map(|pos| self.byte_at(pos));
        if let (Some(preview), Some(cursor)) = (&mut self.preview, origin) {
            preview.cursor = cursor;
        }
        self.resettled();
        Ok(())
    }

    /// Window-local presentation values without activating that window.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert!(!vim.window_options(Rd(1)).unwrap().wrap);
    /// ```
    ///
    /// # Errors
    /// Gone for a context the session does not retain.
    pub fn window_options(
        &self,
        window: Rd,
    ) -> Result<&reovim_client_api::chrome::view_options::Values, Error> {
        if self.window_id == Some(window) {
            return Ok(&self.window.view_options);
        }
        self.windows
            .get(&window)
            .map(|state| &state.view_options)
            .ok_or(Error::Gone)
    }

    /// The window's source, shared independently of the focused context.
    /// See `window_options` for binding an identity.
    ///
    /// # Errors
    /// Gone for an unknown context.
    pub fn window_source(&self, window: Rd) -> Result<Option<Rd>, Error> {
        Ok(self.retained_window(window)?.source)
    }

    /// Logical line and character column for a passive context, zero-based.
    /// See `window_options` for binding an identity.
    ///
    /// # Errors
    /// Gone for an unknown context or retired Buffer; Busy when its
    /// character column requires a nonresident paged row.
    pub fn window_position(&self, window: Rd) -> Result<(usize, usize), Error> {
        let state = self.retained_window(window)?;
        let buffer = self.retained_buffer(state)?;
        if let Some(page) = buffer.paging {
            return self.paged_window_position(window, page);
        }
        let byte = if self.window_id == Some(window) {
            state.cursor
        } else {
            byte_in_text(&buffer.text, state.position)
        };
        let text = &buffer.text[..byte];
        Ok((
            text.matches('\n').count(),
            text.rsplit('\n').next().unwrap_or("").chars().count(),
        ))
    }

    fn paged_window_position(
        &self,
        window: Rd,
        page: crate::Paging,
    ) -> Result<(usize, usize), Error> {
        if self.window_id == Some(window) {
            return Ok(self.position());
        }
        let state = self.retained_window(window)?;
        let buffer = self.retained_buffer(state)?;
        if !page.holds(state.position.line, buffer.text.len()) {
            return Err(Error::Busy);
        }
        let local = crate::Pos {
            line: state.position.line - page.first,
            ..state.position
        };
        let byte = byte_in_text(&buffer.text, local);
        let before = &buffer.text[..byte];
        Ok((
            state.position.line,
            before.rsplit('\n').next().unwrap_or("").chars().count(),
        ))
    }

    /// Buffer-local and session file marks as seen from a retained window.
    /// See `window_options` for binding an identity.
    ///
    /// # Errors
    /// Gone for an unknown context or retired Buffer.
    pub fn window_marks(
        &self,
        window: Rd,
    ) -> Result<alloc::vec::Vec<(char, crate::Pos, Option<Rd>)>, Error> {
        let buffer = self.retained_buffer(self.retained_window(window)?)?;
        let order = ('a'..='z').chain(['\'', '.', '[', ']', '<', '>']);
        let mut result: alloc::vec::Vec<_> = order
            .filter_map(|name| {
                buffer.marks.local.get(&name).map(|&pos| (name, pos, None))
            })
            .collect();
        result.extend(
            self.files
                .iter()
                .map(|(&name, &(source, pos))| (name, pos, Some(source))),
        );
        Ok(result)
    }

    /// Window-local jump traversal, without selecting it.
    /// See `window_options` for binding an identity.
    ///
    /// # Errors
    /// Gone for an unknown context.
    pub fn window_jumps(
        &self,
        window: Rd,
    ) -> Result<(usize, JumpPlaces), Error> {
        let state = self.retained_window(window)?;
        let list = state
            .jumps
            .list
            .iter()
            .map(|jump| {
                (
                    jump.pos,
                    jump.source.filter(|source| Some(*source) != state.source),
                )
            })
            .collect();
        Ok((state.jumps.at, list))
    }

    /// Text of a retained logical line, or None for a nonresident page.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(1), None, b"a\nb\n", 10, 0, None);
    /// assert_eq!(vim.draft_line(Rd(1), 1), Some("b"));
    /// ```
    #[must_use]
    pub fn draft_line(&self, draft: Rd, line: usize) -> Option<&str> {
        let state = self.retained_buffer_for(draft).ok()?;
        let first = state.paging.map_or(0, |page| page.first);
        let row = line.checked_sub(first)?;
        let text = state.text.lines().nth(row);
        if state.paging.is_some() { text } else { Some(text.unwrap_or("")) }
    }

    /// Places reachable with Ctrl-O/I, including this window's live cursor.
    /// Unlike the raw jumps cell this snapshot omits redundant departures.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let vim = reovim_plugin_vim::Vim::default();
    /// assert!(vim.jump_listing(Rd(1)).is_err());
    /// ```
    ///
    /// # Errors
    /// Gone if the window has closed.
    pub fn jump_listing(
        &self,
        window: Rd,
    ) -> Result<(usize, JumpPlaces), Error> {
        let state = self.retained_window(window)?;
        let here = crate::Jump {
            pos: self.retained_position(window)?,
            source: state.source,
        };
        let mut jumps = state.jumps.clone();
        jumps.clean(here);
        if jumps.at == jumps.list.len() {
            jumps.list.push(here);
        }
        let list = jumps.list.iter().map(|j| (j.pos, j.source)).collect();
        Ok((jumps.at, list))
    }

    pub(crate) fn retained_position(
        &self,
        window: Rd,
    ) -> Result<crate::Pos, Error> {
        let state = self.retained_window(window)?;
        Ok(if self.window_id == Some(window) {
            self.pos_at(state.cursor)
        } else {
            state.position
        })
    }

    /// The source selected by the alternate-buffer command in this window.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.bind_window(Rd(1)).unwrap();
    /// assert_eq!(vim.window_alternate(Rd(1)), Ok(None));
    /// ```
    ///
    /// # Errors
    /// Gone when the window has no Vim context.
    pub fn window_alternate(&self, window: Rd) -> Result<Option<Rd>, Error> {
        Ok(self.retained_window(window)?.alt)
    }

    pub(crate) fn retained_window(
        &self,
        window: Rd,
    ) -> Result<&crate::WindowState, Error> {
        if self.window_id == Some(window) {
            return Ok(&self.window);
        }
        self.windows.get(&window).ok_or(Error::Gone)
    }

    pub(crate) fn retained_buffer(
        &self,
        window: &crate::WindowState,
    ) -> Result<&crate::BufferState, Error> {
        if window.buffer == self.window.buffer {
            return Ok(&self.buffer_state);
        }
        self.buffers.get(&window.buffer.ok_or(Error::Gone)?).ok_or(Error::Gone)
    }

    /// Apply a Client-calculated pointer position without changing focus.
    /// A click ends operators/Visual; scrolling retains their policy.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// use reovim_client_api::chrome::rows::Position;
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.opened(Rd(20), None, b"one\ntwo\n", 3, 0, None);
    /// vim.bind_window(Rd(1)).unwrap();
    /// vim.pointed(Rd(1), Position { cursor: 4, top: 0, want: 0 }, true)
    ///     .unwrap();
    /// assert_eq!(vim.position(), (1, 0));
    /// ```
    ///
    /// # Errors
    /// Gone for an unknown context, Invalid for unmappable source positions;
    /// command-line input capture refuses a click with Busy.
    pub fn pointed(
        &mut self,
        window: Rd,
        position: reovim_client_api::chrome::rows::Position,
        click: bool,
    ) -> Result<Effect, Error> {
        let active = self.window_id == Some(window);
        if active && click && self.mode == Mode::Command {
            return Err(Error::Busy);
        }
        let buffer = self.retained_buffer(self.retained_window(window)?)?;
        if buffer.lossy {
            return Err(Error::Invalid);
        }
        let inserting =
            active && matches!(self.mode, Mode::Insert | Mode::Replace);
        let tabstop =
            crate::counted(self.retained_window(window)?.view_options.tabstop);
        let point = pointer_place(
            &buffer.text,
            buffer.paging,
            position,
            inserting,
            tabstop,
        )?;
        Ok(self.apply_pointer(window, point, click))
    }

    /// Apply a pointer position using a validated transient page.
    /// Passive windows retain only global positions; their page is not cached.
    /// The host must fence Resource identity and generation before this call.
    ///
    /// # Errors
    /// Gone for a missing context, Invalid for malformed positions, Busy
    /// while command input owns the active window.
    pub fn pointed_page(
        &mut self,
        window: Rd,
        position: reovim_client_api::chrome::rows::Position,
        click: bool,
        prepared: crate::PreparedPage,
    ) -> Result<Effect, Error> {
        let active = self.window_id == Some(window);
        if active && self.mode == Mode::Command {
            return Err(Error::Busy);
        }
        let state = self.retained_window(window)?;
        if self.retained_buffer(state)?.paging.is_none() {
            return Err(Error::Stale);
        }
        let tabstop = crate::counted(state.view_options.tabstop);
        let point = pointer_place(
            &prepared.text,
            Some(prepared.page),
            position,
            false,
            tabstop,
        )?;
        if active {
            self.install_page(prepared);
        }
        Ok(self.apply_pointer(window, point, click))
    }

    fn apply_pointer(
        &mut self,
        window: Rd,
        point: PointerPlace,
        click: bool,
    ) -> Effect {
        let PointerPlace { cursor, top, place, want, row_top, row_want } =
            point;
        let active = self.window_id == Some(window);
        if !active {
            let state = self.windows.get_mut(&window).expect("checked window");
            state.position = place;
            state.cursor = cursor;
            state.top = top;
            state.row_top = Some(row_top);
            state.want = want;
            return Effect::Moved;
        }
        if click {
            self.leave_pointer_selection();
        }
        let effect = self.arrow(|vim| vim.go(cursor));
        self.window.position = place;
        self.window.top = top;
        self.window.row_top = Some(row_top);
        self.window.want = want;
        self.row_want = Some(row_want);
        effect
    }

    fn leave_pointer_selection(&mut self) {
        if matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
        self.focus_seam();
    }

    /// Save the active view before a host operation that may fail.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// let checkpoint = vim.checkpoint_window();
    /// vim.restore_window(checkpoint).unwrap();
    /// ```
    #[must_use]
    pub fn checkpoint_window(&self) -> WindowCheckpoint {
        WindowCheckpoint {
            id: self.window_id,
            state: self.window.clone(),
            mode: self.mode,
        }
    }

    /// Restore the same window after a refused prepared rebind.
    /// See [`Self::checkpoint_window`].
    ///
    /// # Errors
    /// Stale if another window was activated since the checkpoint.
    pub fn restore_window(
        &mut self,
        saved: WindowCheckpoint,
    ) -> Result<(), Error> {
        if self.window_id != saved.id {
            return Err(Error::Stale);
        }
        let old = core::mem::replace(&mut self.window, saved.state);
        if old.buffer != self.window.buffer {
            self.switch_buffer(old.buffer);
        }
        self.mode = saved.mode;
        Ok(())
    }

    /// Prepare a passive context without changing focus or modal state.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// use reovim_plugin_vim::{Vim, windows::WindowStart};
    /// let mut vim = Vim::default();
    /// vim.prepare_window(WindowStart {
    ///     window: Rd(2), origin: None, buffer: Rd(20), source: None,
    ///     bytes: b"text\n", rows: 10, line: 0,
    /// }).unwrap();
    /// vim.activate_window(Rd(2)).unwrap();
    /// assert_eq!(vim.text(), "text\n");
    /// ```
    ///
    /// # Errors
    /// Busy for an occupied window, Gone for an unknown origin, Stale if
    /// the active Buffer needs its normal reload before attachment.
    pub fn prepare_window(
        &mut self,
        start: WindowStart<'_>,
    ) -> Result<(), Error> {
        self.prepared_window(start, false)
    }

    /// Replace a passive context after all host preparation succeeds.
    /// Uses [`WindowStart`] as `prepare_window` does.
    ///
    /// # Errors
    /// Busy for the active context; Gone for a missing window.
    pub fn rebind_window(
        &mut self,
        start: WindowStart<'_>,
    ) -> Result<(), Error> {
        if self.window_id == Some(start.window) {
            return Err(Error::Busy);
        }
        if !self.windows.contains_key(&start.window) {
            return Err(Error::Gone);
        }
        self.prepared_window(start, true)
    }

    fn prepared_window(
        &mut self,
        start: WindowStart<'_>,
        replace: bool,
    ) -> Result<(), Error> {
        if start.window == NONE {
            return Err(Error::Invalid);
        }
        if !replace
            && (self.window_id == Some(start.window)
                || self.windows.contains_key(&start.window))
        {
            return Err(Error::Busy);
        }
        let origin = if replace { Some(start.window) } else { start.origin };
        self.prepare_buffer(start.buffer, start.source, start.bytes)?;
        let mut state = self.copy_origin(origin)?;
        if state.buffer != Some(start.buffer) {
            state.fold_buffer(start.buffer);
        }
        if state.buffer != Some(start.buffer) || start.line > 0 {
            let text = &self.retained_buffer_for(start.buffer)?.text;
            state.position = opening_position(&state, &start, text);
            state.top = state.position.line;
            state.want = 0;
            state.alt =
                state.source.filter(|source| Some(*source) != start.source);
        }
        state.folds.prepare(
            &self.retained_buffer_for(start.buffer)?.text,
            &state.view_options,
        );
        state.buffer = Some(start.buffer);
        state.source = start.source;
        state.rows = start.rows;
        state.anchor = 0;
        state.to_end = false;
        state.block = None;
        self.windows.insert(start.window, state);
        Ok(())
    }

    fn retained_buffer_for(
        &self,
        buffer: Rd,
    ) -> Result<&crate::BufferState, Error> {
        if self.window.buffer == Some(buffer) {
            return Ok(&self.buffer_state);
        }
        self.buffers.get(&buffer).ok_or(Error::Gone)
    }

    fn copy_origin(
        &self,
        origin: Option<Rd>,
    ) -> Result<crate::WindowState, Error> {
        let Some(origin) = origin else {
            return Ok(crate::WindowState {
                view_options: self.view_defaults.clone(),
                ..crate::WindowState::default()
            });
        };
        if self.window_id == Some(origin) {
            let mut state = self.window.clone();
            state.position = self.pos_at(state.cursor);
            return Ok(state);
        }
        self.windows.get(&origin).cloned().ok_or(Error::Gone)
    }

    fn prepare_buffer(
        &mut self,
        buffer: Rd,
        source: Option<Rd>,
        bytes: &[u8],
    ) -> Result<(), Error> {
        // Attachment bytes are an initial projection, not the retained page.
        if self
            .retained_buffer_for(buffer)
            .is_ok_and(|state| state.paging.is_some())
        {
            return Ok(());
        }
        let text = alloc::string::String::from_utf8_lossy(bytes);
        if self.window.buffer == Some(buffer) {
            return (text == self.buffer_state.text)
                .then_some(())
                .ok_or(Error::Stale);
        }
        let mut state = self.buffers.remove(&buffer).unwrap_or_default();
        state.lossy = matches!(text, alloc::borrow::Cow::Owned(_));
        if text != state.text {
            refresh_buffer(self, buffer, source, &mut state, &text);
        }
        self.buffers.insert(buffer, state);
        Ok(())
    }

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
        if self.mode == Mode::Command {
            return Effect::Nothing;
        }
        if matches!(self.mode, Mode::Normal | Mode::Window) {
            self.focus_seam();
            return Effect::Moved;
        }
        let effect = self.ran(|vim| match vim.mode {
            Mode::Insert => vim.leave_insert(),
            Mode::Replace => vim.leave_replace(),
            Mode::Visual(_) => vim.leave_visual(),
            Mode::Command | Mode::Normal | Mode::Window => Effect::Moved,
        });
        self.focus_seam();
        effect
    }

    /// Start a fresh insertion in the window selected by a quick focus move.
    /// Paged views retain their restricted Normal input.
    ///
    /// ```
    /// use reovim_plugin_vim::{Mode, Vim};
    /// let mut vim = Vim::default();
    /// vim.resume_window_insert();
    /// assert_eq!(vim.mode(), Mode::Insert);
    /// ```
    pub fn resume_window_insert(&mut self) {
        if self.mode == Mode::Normal && !self.is_paged() {
            self.repeat.record.push(crate::Key::Char('i'));
            self.enter_insert();
        }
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
        self.check_activation(window)?;
        let target = self.retained_window(window)?;
        let buffer = self.retained_buffer(target)?;
        let off_page = buffer.paging.is_some_and(|page| {
            !page.holds(target.position.line, buffer.text.len())
        });
        if off_page {
            return Err(Error::Busy);
        }
        self.select_window(window);
        self.window.cursor = self.byte_at(self.window.position);
        self.resettled();
        Ok(())
    }

    pub(crate) fn check_activation(&self, window: Rd) -> Result<(), Error> {
        let target = self.retained_window(window)?;
        if matches!(self.mode, Mode::Insert | Mode::Replace | Mode::Command) {
            return Err(Error::Busy);
        }
        self.retained_buffer(target)?;
        Ok(())
    }

    pub(crate) fn select_window(&mut self, window: Rd) {
        if self.window_id == Some(window) {
            return;
        }
        if matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
        self.window.position = self.pos_at(self.window.cursor);
        let next = self.windows.remove(&window).expect("checked window");
        let old = core::mem::replace(&mut self.window, next);
        if old.buffer != self.window.buffer {
            self.switch_buffer(old.buffer);
        }
        if let Some(id) = self.window_id.replace(window) {
            self.windows.insert(id, old);
        }
        self.focus_seam();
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
    /// Active windows with another context are Busy; unknown identities
    /// are Gone. The final active context may be released.
    pub fn close_window(&mut self, window: Rd) -> Result<(), Error> {
        if self.window_id == Some(window) && !self.windows.is_empty() {
            return Err(Error::Busy);
        }
        if self.window_id == Some(window) {
            self.leave();
            self.window_id = None;
            self.window = crate::WindowState::default();
            return Ok(());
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
        if let Some(page) = buffer.paging {
            let position = self.retained_position(window)?;
            return Ok(window::View {
                over: state.buffer.unwrap_or(NONE),
                cursor: (position.line * page.stride + position.column) as u64,
                top: state.row_top.unwrap_or(state.top * page.stride) as u64,
                shape: BLOCK,
                spans: alloc::vec![],
                status: alloc::string::String::new(),
            });
        }
        let top = if state.top == 0 {
            0
        } else {
            buffer
                .text
                .match_indices('\n')
                .nth(state.top - 1)
                .map_or(buffer.text.len(), |(at, _)| at + 1)
        };
        let top = if state.view_options.wrap {
            state.row_top.unwrap_or(top)
        } else {
            top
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
            state.fold_edit(buffer, &self.buffer_state.text, edit);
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
        state.row_top = None;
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

#[derive(Clone, Copy)]
struct PointerPlace {
    cursor: usize,
    top: usize,
    place: crate::Pos,
    want: usize,
    row_top: usize,
    row_want: u64,
}

fn pointer_place(
    text: &str,
    page: Option<crate::Paging>,
    mut position: reovim_client_api::chrome::rows::Position,
    inserting: bool,
    tabstop: usize,
) -> Result<PointerPlace, Error> {
    let origin = page.map_or(0, |page| page.first * page.stride);
    position.cursor =
        position.cursor.checked_sub(origin as u64).ok_or(Error::Busy)?;
    position.top =
        position.top.checked_sub(origin as u64).ok_or(Error::Busy)?;
    let position = pointer_position(text, position, inserting)?;
    let cursor = crate::counted(position.cursor);
    let top = text[..crate::counted(position.top)].matches('\n').count();
    let before = &text[..cursor];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    let first = page.map_or(0, |page| page.first);
    let place = crate::Pos { line: line + first, column: cursor - start };
    let cells = text[start..cursor]
        .chars()
        .fold(0, |cell, c| crate::motion::next_cell(cell, c, tabstop));
    let tab = !inserting && text[cursor..].starts_with('\t');
    let want = if tab {
        crate::motion::next_cell(cells, '\t', tabstop) - 1
    } else {
        cells
    };
    Ok(PointerPlace {
        cursor,
        top: top + first,
        place,
        want,
        row_top: crate::counted(position.top) + origin,
        row_want: position.want,
    })
}

fn pointer_position(
    text: &str,
    mut position: reovim_client_api::chrome::rows::Position,
    inserting: bool,
) -> Result<reovim_client_api::chrome::rows::Position, Error> {
    let cursor = crate::counted(position.cursor);
    let top = crate::counted(position.top);
    if !text.is_char_boundary(cursor) || !text.is_char_boundary(top) {
        return Err(Error::Invalid);
    }
    if inserting {
        return Ok(position);
    }
    let cursor = cursor.min(text.len() - usize::from(text.ends_with('\n')));
    let before = &text[..cursor];
    position.cursor = byte_in_text(
        text,
        crate::Pos {
            line: before.matches('\n').count(),
            column: before.rsplit('\n').next().unwrap_or("").len(),
        },
    ) as u64;
    Ok(position)
}

impl crate::WindowState {
    pub(super) fn forgot(&mut self, draft: Rd, source: Option<Rd>) {
        self.remembered.remove(&draft);
        if let Some(source) = source {
            self.jumps.forget(source);
        }
    }
}

fn opening_position(
    state: &crate::WindowState,
    start: &WindowStart<'_>,
    text: &str,
) -> crate::Pos {
    if start.line == 0 {
        return state
            .remembered
            .get(&start.buffer)
            .map_or_else(crate::Pos::default, |place| place.cursor);
    }
    let last = text.matches('\n').count() - usize::from(text.ends_with('\n'));
    crate::Pos {
        line: crate::counted(start.line.saturating_sub(1)).min(last),
        column: 0,
    }
}

fn refresh_buffer(
    vim: &mut Vim,
    buffer: Rd,
    source: Option<Rd>,
    state: &mut crate::BufferState,
    text: &str,
) {
    let edit = crate::minimal_edit(0, &state.text, text, false);
    for window in vim.windows.values_mut() {
        moved_window(window, &state.marks, Some(buffer), source, &edit);
    }
    moved_window(&mut vim.window, &state.marks, Some(buffer), source, &edit);
    state.marks.moved(
        &edit,
        &mut vim.files,
        &mut [],
        source,
        &mut alloc::collections::VecDeque::new(),
    );
    for window in vim.windows.values_mut() {
        window.fold_edit(Some(buffer), text, &edit);
    }
    vim.window.fold_edit(Some(buffer), text, &edit);
    state.text = text.into();
}

impl crate::WindowState {
    fn fold_buffer(&mut self, buffer: Rd) {
        self.folds.pause();
        if let Some(old) = self.buffer {
            self.remembered.insert(
                old,
                crate::Place {
                    cursor: self.position,
                    top: self.top,
                    options: self.view_options.clone(),
                    folds: self.folds.clone(),
                },
            );
        }
        let folds = if let Some(place) = self.remembered.get(&buffer) {
            self.view_options.clone_from(&place.options);
            place.folds.clone()
        } else {
            crate::folds::State::default()
        };
        self.folds.restore(folds);
    }

    fn fold_edit(
        &mut self,
        buffer: Option<Rd>,
        text: &str,
        edit: &crate::Edit,
    ) {
        if self.buffer == buffer {
            self.folds.edited(text, edit, &self.view_options);
        }
        if let Some(place) = buffer.and_then(|rd| self.remembered.get_mut(&rd))
        {
            place.folds.edited(text, edit, &place.options);
        }
    }
}

impl Vim {
    // A preview operates on the origin's Buffer and window without a focus
    // transition, which would discard the listing's pending Vim state.
    pub(crate) fn with_option_window<T>(
        &mut self,
        window: Rd,
        apply: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, Error> {
        if self.window_id == Some(window) {
            return Ok(apply(self));
        }
        let mut origin = self.windows.remove(&window).ok_or(Error::Gone)?;
        let rows = (self.row_wait.take(), self.row_want.take());
        core::mem::swap(&mut self.window, &mut origin);
        if self.window.buffer != origin.buffer {
            self.switch_buffer(origin.buffer);
        }
        let value = apply(self);
        core::mem::swap(&mut self.window, &mut origin);
        if self.window.buffer != origin.buffer {
            self.switch_buffer(origin.buffer);
        }
        (self.row_wait, self.row_want) = rows;
        self.windows.insert(window, origin);
        Ok(value)
    }
}
