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

impl Vim {
    /// Global byte origin of the resident text, or zero for ordinary text.
    ///
    /// ```
    /// assert_eq!(reovim_plugin_vim::Vim::default().origin(), 0);
    /// ```
    #[must_use]
    pub fn origin(&self) -> usize {
        self.paging.map_or(0, |page| page.first * page.stride)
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
        self.paging.map_or(self.text.len(), |page| page.rows * page.stride)
    }

    /// Whether the current presentation is windowed.
    ///
    /// ```
    /// assert!(!reovim_plugin_vim::Vim::default().is_paged());
    /// ```
    #[must_use]
    pub const fn is_paged(&self) -> bool {
        self.paging.is_some()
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
            && (self.pending.key == Some('r') || key != Key::Char(':'))
    }

    fn showing(&self, line: usize) -> usize {
        let height = self.rows.max(1);
        if line < self.top {
            return line;
        }
        if line >= self.top.saturating_add(height) {
            return line + 1 - height;
        }
        self.top
    }

    pub(crate) fn paged_target(&self, line: usize) -> Option<Effect> {
        let page = self.paging?;
        if page.rows == 0 {
            return None;
        }
        let line = line.min(page.rows.saturating_sub(1));
        let top = self.showing(line);
        let end = top.saturating_add(self.rows.max(1)).min(page.rows);
        let held_end = page.first + self.text.len() / page.stride;
        if line < page.first
            || line >= held_end
            || top < page.first
            || end > held_end
        {
            return Some(Effect::Page(PageWant { line, want: self.want, top }));
        }
        None
    }

    pub(crate) fn verticals(&mut self, down: bool, count: usize) -> Effect {
        if self.paging.is_none() {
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
        self.go_clamped(self.at_screen_column(start, self.want))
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
            || (self.position().0, self.want),
            |change| (change.cursor.0, change.want),
        );
        PageWant { line, want, top: self.showing(line) }
    }

    fn page_change(&self) -> Option<&crate::Change> {
        let redo = self.undone.walking?;
        let made = self.undone.before.len().saturating_sub(self.undone.count);
        let index = if redo { made } else { made.checked_sub(1)? };
        self.undone.before.get(index)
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
        let text = validated(page, bytes, want.line)?;
        page.rows.checked_mul(page.stride).ok_or(Error::NoSpace)?;
        self.finish_page_walk();
        self.text = String::from(text);
        self.paging = Some(page);
        self.lossy = false;
        self.marks.index(&self.text);
        self.top = want.top;
        self.row_top = None;
        self.row_want = None;
        self.cursor = (want.line.saturating_sub(page.first)) * page.stride;
        self.cursor = self.at_screen_column(self.cursor, want.want);
        self.want = want.want;
        self.resettled();
        Ok(())
    }

    fn finish_page_walk(&mut self) {
        let Some(redo) = self.undone.walking.take() else { return };
        if redo {
            self.undone.count = self.undone.count.saturating_sub(1);
        } else {
            self.undone.count =
                (self.undone.count + 1).min(self.undone.before.len().max(1));
        }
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
        self.paging?;
        let (range, name, _, _) = crate::ex_parts(line);
        let address =
            range.is_empty() || range.chars().all(|c| c.is_ascii_digit());
        let command = matches!(
            name,
            "" | "w"
                | "write"
                | "wq"
                | "x"
                | "exit"
                | "q"
                | "quit"
                | "mount"
                | "umount"
                | "stat"
                | "set"
        );
        if address && command {
            return None;
        }
        Some(self.error("Unsupported whole-document command in a paged view"))
    }

    pub(crate) fn paged_key(&mut self, key: Key) -> Option<Effect> {
        if self.paging.is_none() || self.mode == Mode::Command {
            return None;
        }
        if self.pending.key == Some('r') {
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
                )
                | Key::Ctrl('r')
        );
        if allowed && (self.pending.key != Some('g') || key == Key::Char('g')) {
            return None;
        }
        self.pending = Pending::default();
        Some(self.error("Unsupported command in a paged view"))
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
