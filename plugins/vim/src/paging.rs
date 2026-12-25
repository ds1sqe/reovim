//! Fixed-row windows retain global positions without a resident prefix.

use crate::{Effect, Key, Mode, Pending, Vim};
use alloc::string::String;
use reovim_kernel_interface::Error;

/// Geometry of the resident window in a fixed-row presentation.
///
/// ```
/// let page = reovim_plugin_vim::Paging { first: 10, rows: 100, stride: 4 };
/// assert_eq!(page.first * page.stride, 40);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Paging {
    /// Global zero-based row of the resident text's first byte.
    pub first: usize,
    /// Logical rows in the complete presentation.
    pub rows: usize,
    /// Bytes per row, including LF.
    pub stride: usize,
}

/// A logical move whose destination needs another resident window.
///
/// ```
/// let want = reovim_plugin_vim::PageWant { line: 99, want: 10, top: 80 };
/// assert_eq!(want.line, 99);
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageWant {
    /// Global target row.
    pub line: usize,
    /// Wanted display column; MAX retains end-of-line intent.
    pub want: usize,
    /// Global top row needed by the resulting viewport.
    pub top: usize,
}

/// A validated resident page prepared before changing focus.
#[derive(Debug)]
pub struct PreparedPage {
    pub(crate) page: Paging,
    pub(crate) text: String,
    pub(crate) want: PageWant,
}

impl Paging {
    pub(crate) fn holds(self, line: usize, bytes: usize) -> bool {
        line.checked_sub(self.first)
            .and_then(|line| line.checked_mul(self.stride))
            .is_some_and(|at| at < bytes)
    }

    /// Validate and own page bytes before installing them in a Buffer.
    ///
    /// # Errors
    /// Invalid for malformed rows or an absent target; `NoSpace` for overflow.
    pub fn prepare(
        self,
        bytes: &[u8],
        want: PageWant,
    ) -> Result<PreparedPage, Error> {
        let text = validated(self, bytes, want.line)?;
        self.rows.checked_mul(self.stride).ok_or(Error::NoSpace)?;
        Ok(PreparedPage { page: self, text: String::from(text), want })
    }
}

impl Vim {
    /// Global byte origin of the resident text, or zero for ordinary text.
    ///
    /// ```
    /// assert_eq!(reovim_plugin_vim::Vim::default().origin(), 0);
    /// ```
    #[must_use]
    pub fn origin(&self) -> usize {
        self.buffer_state.paging.map_or(0, |page| page.first * page.stride)
    }

    /// Complete logical byte extent, independent of the resident window.
    ///
    /// ```
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// vim.loaded(b"a\n");
    /// assert_eq!(vim.logical_length(), 2);
    /// ```
    #[must_use]
    pub fn logical_length(&self) -> usize {
        self.buffer_state.paging.map_or(self.buffer_state.text.len(), |page| {
            page.rows * page.stride
        })
    }

    /// Whether the current presentation is windowed.
    ///
    /// ```
    /// assert!(!reovim_plugin_vim::Vim::default().is_paged());
    /// ```
    #[must_use]
    pub const fn is_paged(&self) -> bool {
        self.buffer_state.paging.is_some()
    }

    /// Whether a normal paged key may run during a captured background save.
    /// Commands retain their existing ordering behind durable completion.
    ///
    /// ```
    /// use reovim_plugin_vim::{Key, Vim};
    /// assert!(!Vim::default().background_key(Key::Char('j')));
    /// ```
    #[must_use]
    pub fn background_key(&self, key: Key) -> bool {
        self.is_paged()
            && self.mode == Mode::Normal
            && (self.pending.key == Some('r')
                || !matches!(key, Key::Char(':' | 'Z')))
    }

    fn showing(&self, line: usize) -> usize {
        let height = self.window.rows.max(1);
        if line < self.window.top {
            return line;
        }
        if line >= self.window.top.saturating_add(height) {
            return line + 1 - height;
        }
        self.window.top
    }

    pub(crate) fn paged_target(&self, line: usize) -> Option<Effect> {
        let page = self.buffer_state.paging?;
        if page.rows == 0 {
            return None;
        }
        let line = line.min(page.rows.saturating_sub(1));
        let top = self.showing(line);
        let end = top.saturating_add(self.window.rows.max(1)).min(page.rows);
        let held_end = page.first + self.buffer_state.text.len() / page.stride;
        if line < page.first
            || line >= held_end
            || top < page.first
            || end > held_end
        {
            return Some(Effect::Page(PageWant {
                line,
                want: self.window.want,
                top,
            }));
        }
        None
    }

    pub(crate) fn verticals(&mut self, down: bool, count: usize) -> Effect {
        if self.buffer_state.paging.is_none() {
            return self.repeat(count, |vim| vim.vertical(down));
        }
        let line = self.position().0;
        let line = if down {
            line.saturating_add(count).min(self.line_count() - 1)
        } else {
            line.saturating_sub(count)
        };
        self.keep_want = true;
        if let Some(effect) = self.paged_target(line) {
            return effect;
        }
        let start = self.line_at(line).unwrap_or(0);
        self.go_clamped(self.at_screen_column(start, self.window.want))
    }

    /// A window needed after geometry changes, without moving the cursor.
    ///
    /// ```
    /// assert_eq!(reovim_plugin_vim::Vim::default().page_needed(), None);
    /// ```
    #[must_use]
    pub fn page_needed(&self) -> Option<PageWant> {
        match self.paged_target(self.position().0) {
            Some(Effect::Page(want)) => Some(want),
            _ => None,
        }
    }

    /// The current global position, or the saved cursor of a pending undo.
    ///
    /// ```
    /// assert_eq!(reovim_plugin_vim::Vim::default().page_wanted().line, 0);
    /// ```
    #[must_use]
    pub fn page_wanted(&self) -> PageWant {
        let (line, want) = self.page_change().map_or_else(
            || (self.position().0, self.window.want),
            |change| (change.cursor.0, change.want),
        );
        PageWant { line, want, top: self.showing(line) }
    }

    fn page_change(&self) -> Option<&crate::Change> {
        self.buffer_state.undone.walking?;
        self.buffer_state.undone.crossed()
    }

    /// Install a validated window without treating recentering as an edit.
    /// Global row/byte positions remain independent of its byte storage.
    ///
    /// ```
    /// use reovim_plugin_vim::{Vim, Paging, PageWant};
    /// let mut vim = Vim::default();
    /// let page = Paging { first: 10, rows: 100, stride: 4 };
    /// let want = PageWant { line: 11, want: 1, top: 10 };
    /// vim.loaded_page(page, b"aaa\nbbb\n", &want).unwrap();
    /// assert_eq!(vim.position(), (11, 1));
    /// assert_eq!(vim.view(1).cursor, 45);
    /// ```
    ///
    /// # Errors
    /// `Invalid` for malformed UTF-8/rows or an absent target; `NoSpace` for
    /// logical extents that cannot be represented on this Client.
    pub fn loaded_page(
        &mut self,
        page: Paging,
        bytes: &[u8],
        want: &PageWant,
    ) -> Result<(), Error> {
        let prepared = page.prepare(bytes, want.clone())?;
        self.buffer_state.undone.walking = None;
        self.install_page(prepared);
        Ok(())
    }

    pub(crate) fn install_page(&mut self, prepared: PreparedPage) {
        let PreparedPage { page, text, want } = prepared;
        *self.buffer_state.text = text;
        self.replacing.clear();
        self.buffer_state.paging = Some(page);
        self.buffer_state.raw = None;
        self.buffer_state.marks.index(&self.buffer_state.text);
        self.window.top = want.top;
        self.window.row_top = None;
        self.row_want = None;
        self.window.cursor =
            (want.line.saturating_sub(page.first)) * page.stride;
        self.window.cursor =
            self.at_screen_column(self.window.cursor, want.want);
        self.window.want = want.want;
        self.resettled();
    }

    /// Global destination for preparing a retained paged window's focus.
    ///
    /// # Errors
    /// Gone for a missing window or Buffer.
    pub fn window_page_wanted(
        &self,
        window: reovim_kernel_interface::Rd,
    ) -> Result<Option<PageWant>, Error> {
        let state = self.retained_window(window)?;
        let buffer = self.retained_buffer(state)?;
        if buffer.paging.is_none() {
            return Ok(None);
        }
        let position = self.retained_position(window)?;
        Ok(Some(PageWant {
            line: position.line,
            want: state.want,
            top: state.top,
        }))
    }

    /// Install a prepared page and focus its retained window atomically.
    /// The host must fence Resource identity and page generation immediately
    /// before this call; this engine has no source I/O authority.
    ///
    /// # Errors
    /// Busy for captured input, Gone for an unknown context, Stale for
    /// a destination that changed after preparation.
    pub fn activate_page(
        &mut self,
        window: reovim_kernel_interface::Rd,
        prepared: PreparedPage,
    ) -> Result<(), Error> {
        let want = self.window_page_wanted(window)?.ok_or(Error::Stale)?;
        if want != prepared.want {
            return Err(Error::Stale);
        }
        self.check_activation(window)?;
        self.select_window(window);
        self.install_page(prepared);
        Ok(())
    }

    pub(crate) fn absolute_effect(&self, mut effect: Effect) -> Effect {
        let origin = self.origin() as u64;
        let Effect::Edits(edits) = &mut effect else { return effect };
        for edit in edits {
            edit.at += origin;
        }
        effect
    }

    pub(crate) fn paged_ex(&mut self, line: &str) -> Option<Effect> {
        self.buffer_state.paging?;
        let (range, name, bang, arg) = crate::ex_parts(line);
        let name = crate::bins::canonical(name);
        let address =
            range.is_empty() || range.chars().all(|c| c.is_ascii_digit());
        let command = matches!(
            name,
            "" | "write"
                | "update"
                | "wall"
                | "wq"
                | "xit"
                | "exit"
                | "cquit"
                | "qall"
                | "wqall"
                | "xall"
                | "close"
                | "hide"
                | "only"
                | "bdelete"
                | "quit"
                | "mount"
                | "umount"
                | "ExplorerToggle"
                | "WindowMode"
                | "stat"
                | "set"
        );
        let edit = name == "edit" && (bang || arg.is_empty());
        let leave = bang && name == "tabclose";
        if address && (command || edit || leave) {
            return None;
        }
        Some(self.lacks("Unsupported whole-document command in a paged view"))
    }

    pub(crate) fn paged_key(&mut self, key: Key) -> Option<Effect> {
        if self.buffer_state.paging.is_none() || self.mode == Mode::Command {
            return None;
        }
        if self.pending.key == Some('g')
            && key == Key::Char('?')
            && self.can_show_keys(self.pending.count)
        {
            return None;
        }
        if self.pending.key == Some('z')
            && matches!(key, Key::Char('l' | 'h' | 's' | 'e' | 't' | 'z' | 'b'))
        {
            return None;
        }
        if self.pending.key == Some('z') {
            self.pending = Pending::default();
            return Some(self.lacks("Unsupported folds in a paged view"));
        }
        if key == Key::Char('Z')
            || self.pending.key == Some('Z') && key == Key::Char('Q')
        {
            return None;
        }
        // `<C-\>` takes the key after it, as in the text view.
        if matches!(key, Key::Char('z') | Key::Ctrl('\\')) {
            return None;
        }
        if matches!(self.pending.key, Some('r' | '\u{17}')) {
            return None;
        }
        let allowed = matches!(
            key,
            Key::Esc
                | Key::Char(
                    '0'..='9'
                        | 'h'
                        | 'j'
                        | 'k'
                        | 'l'
                        | 'g'
                        | 'G'
                        | 'r'
                        | 'u'
                        | ':'
                        | '/'
                        | '?'
                )
                | Key::Ctrl('r' | 'w' | 'e' | 'y')
        );
        if allowed
            && (self.pending.key != Some('g')
                || matches!(key, Key::Char('g' | 'j' | 'k')))
        {
            return None;
        }
        self.pending = Pending::default();
        Some(self.lacks("Unsupported command in a paged view"))
    }

    /// A search looks at the text in hand, which is a part of the file here.
    pub(crate) fn paged_search(&mut self) -> Option<Effect> {
        self.is_paged()
            .then(|| self.lacks("Unsupported command in a paged view"))
    }

    /// Refuse what a paged view does not have, for the reason `why`.
    fn lacks(&mut self, why: &str) -> Effect {
        self.held.lacking = true;
        self.error(why)
    }

    /// Whether a key was refused as a command that a paged view does not
    /// have. It is said once.
    ///
    /// ```
    /// assert!(!reovim_plugin_vim::Vim::default().lacked_command());
    /// ```
    pub fn lacked_command(&mut self) -> bool {
        core::mem::take(&mut self.held.lacking)
    }
}

fn validated(page: Paging, bytes: &[u8], line: usize) -> Result<&str, Error> {
    if page.stride == 0 || page.first > page.rows {
        return Err(Error::Invalid);
    }
    let text = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    if !bytes.len().is_multiple_of(page.stride)
        || bytes.len() / page.stride > page.rows - page.first
    {
        return Err(Error::Invalid);
    }
    if !bytes.chunks(page.stride).all(|row| {
        row.last() == Some(&b'\n') && !row[..row.len() - 1].contains(&b'\n')
    }) {
        return Err(Error::Invalid);
    }
    if (page.rows == 0 && (page.first != 0 || line != 0))
        || (page.rows != 0 && bytes.is_empty())
        || (!bytes.is_empty()
            && (line < page.first
                || line - page.first >= bytes.len() / page.stride))
    {
        return Err(Error::Invalid);
    }
    Ok(text)
}
