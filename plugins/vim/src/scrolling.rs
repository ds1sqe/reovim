//! Window-top commands retain a continuation until layout can answer.

use crate::{Effect, Mode, RowWant, Scroll, Vim, rows::Waiting};

#[derive(Clone, Copy)]
pub struct PointerPlace {
    pub cursor: usize,
    pub top: usize,
    pub place: crate::Pos,
    pub want: usize,
    pub row_top: usize,
    pub row_want: u64,
}

impl Vim {
    /// Scroll to keep the cursor in the visible rows.
    pub(crate) fn scrolled(&mut self, height: usize) {
        self.reveal(self.position().0, height.max(1));
    }

    /// The window has `rows` rows now. Fewer than before scroll it no
    /// more than the cursor needs: the layout draws an inactive window
    /// so, and it stays there when it gets the focus.
    pub(crate) fn has_rows(&mut self, rows: usize) {
        let before = core::mem::replace(&mut self.window.rows, rows);
        let line = self.position().0;
        // The colon prompt borrows display rows without moving in the file.
        let borrowed = self.mode == Mode::Command && self.prompt.at == ':';
        let shown = line < self.window.top.saturating_add(before);
        let below = self.window.top.saturating_add(rows.max(1));
        if !borrowed && shown && line >= below {
            self.window.top = line + 1 - rows.max(1);
        }
    }

    /// As nvim, a key starts from a window that shows the cursor, and
    /// no frame need have been painted since the last.
    pub(crate) fn start_shown(&mut self, line: usize) {
        if self.window.rows > 0 && self.preview.is_none() {
            self.reveal(line, self.window.rows);
        }
    }

    /// As nvim, no further than `line` needs when it is near, and with
    /// `line` in the middle when it is not.
    fn reveal(&mut self, line: usize, height: usize) {
        let top = self.window.top;
        let below = top.saturating_add(height);
        let edge = if line < top {
            let near = (height / 2).saturating_sub(1).max(2);
            (top - line < near).then_some(line)
        } else if line < below {
            return;
        } else {
            // nvim counts as many lines after it as before it.
            let far = line - below;
            let after = (self.line_count() - 1 - line).min(far).max(1);
            (far + after < height).then(|| line + 1 - height)
        };
        // Down by as many rows as there are, or one more, nvim leaves
        // the odd row above the line, else below it.
        let odd = line >= below && line - below <= height;
        let above = (height - usize::from(!odd)) / 2;
        let last = self.line_count().saturating_sub(height);
        self.window.top =
            edge.unwrap_or_else(|| line.saturating_sub(above).min(last));
    }

    /// As nvim, a scroll leaves the wanted column, and the cursor goes
    /// there on another line, unless that part of it is not on the screen
    /// or is so near its edge that the cursor would scroll it again.
    pub(crate) fn kept_column(&mut self, from: usize, want: usize) {
        self.window.want = want;
        let start = self.line_start(self.window.cursor);
        let to = self.at_screen_column(start, want) + self.origin();
        let top = self.window.row_top.unwrap_or(0);
        let (first, last) = self.room.take().unwrap_or((top, usize::MAX));
        if start != self.line_start(from) && (first..=last).contains(&to) {
            self.wanted_in(start, want);
        }
    }

    /// Where the cursor may be without moving the top of the scroll that is
    /// about to be applied: bytes of the source, the last one included.
    ///
    /// ```
    /// use reovim_client_api::chrome::rows::Position;
    /// use reovim_plugin_vim::{Effect, Vim, keyed};
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// let at = |room: Option<(usize, usize)>| {
    ///     let mut vim = Vim::default();
    ///     vim.loaded(b"abcd\nabcd\n");
    ///     let press = Press { key: 0, when: 0, source: NONE };
    ///     let mut last = Effect::Nothing;
    ///     for key in [Key::Char('$'), Key::Ctrl('e')] {
    ///         last = vim.key(keyed(key, origin::TYPED, &press));
    ///     }
    ///     let Effect::Rows(want) = last else { panic!("a row request") };
    ///     if let Some((first, last)) = room {
    ///         vim.scroll_room(first, last);
    ///     }
    ///     let position = Position { cursor: 5, top: 5, want: 0 };
    ///     vim.row_found(want.epoch, position);
    ///     vim.position()
    /// };
    /// assert_eq!(at(None), (1, 3));
    /// assert_eq!(at(Some((5, 6))), (1, 0));
    /// ```
    pub const fn scroll_room(&mut self, first: usize, last: usize) {
        self.room = Some((first, last));
    }

    /// A click ends a selection and whatever waits for a key.
    pub(crate) fn leave_pointer_selection(&mut self) {
        if matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
        // The click may yet take its indent, within the same step, and
        // the insert it is in goes on.
        let insert = (self.indent, self.joining);
        let inserting = matches!(self.mode, Mode::Insert | Mode::Replace);
        let record = core::mem::take(&mut self.repeat.record);
        self.focus_seam();
        (self.indent, self.joining) = insert;
        if inserting {
            self.repeat.record = record;
        }
    }

    /// A click or the wheel in the active window.
    pub(crate) fn pointer_moved(
        &mut self,
        mut at: PointerPlace,
        click: bool,
    ) -> Effect {
        let (from, want) = (self.window.cursor, self.window.want);
        let before = self.position();
        let mut effect = self.arrow(|vim| vim.wheeled(at.cursor));
        if at.row_top > from {
            at.row_top -= at.cursor.saturating_sub(self.window.cursor);
        }
        if self.window.cursor != from {
            self.typing.pointed();
        }
        // No key of its own brings an indent dropped to marks and folds.
        self.changing(before, &mut effect, true);
        self.window.top = at.top;
        self.window.row_top = Some(at.row_top);
        if click || self.preview.is_some() {
            self.window.want = at.want;
        } else {
            self.kept_column(from, want);
        }
        self.window.position = self.pos_at(self.window.cursor);
        self.row_want = Some(at.row_want);
        effect
    }

    /// The second key after `z`, in normal and visual mode alike.
    pub(crate) fn view_command(
        &mut self,
        c: char,
        count: usize,
    ) -> Option<Effect> {
        let effect = match c {
            'c' | 'o' | 'C' | 'O' | 'a' | 'R' | 'M' | 'j' | 'k' | 'v' => {
                self.fold_control(c, count.max(1))
            }
            'l' | 'h' | 's' | 'e' => self.side_command(c, count),
            't' | 'z' | 'b' => self.align_command(c, count),
            _ => return None,
        };
        self.settle(&effect);
        Some(effect)
    }

    pub(crate) fn scroll_command(&mut self, key: char, count: usize) -> Effect {
        let height = self.window.rows.max(1);
        let (kind, distance) = match key {
            'd' | 'u' => (Scroll::Half, self.half_page(count, height)),
            'f' | 'b' => (
                Scroll::Page,
                height.saturating_sub(2).max(1).saturating_mul(count.max(1)),
            ),
            _ => (Scroll::Rows, count.max(1)),
        };
        let distance = i64::try_from(distance).unwrap_or(i64::MAX);
        let delta =
            if matches!(key, 'b' | 'u' | 'y') { -distance } else { distance };
        self.scroll_request(kind, self.window.cursor, delta)
    }

    fn half_page(&mut self, count: usize, height: usize) -> usize {
        if count != 0 {
            self.window.scroll = count.min(height);
        }
        if self.window.scroll == 0 {
            (height / 2).max(1)
        } else {
            self.window.scroll.min(height)
        }
    }

    pub(crate) fn align_command(&mut self, key: char, count: usize) -> Effect {
        let height = self.window.rows.max(1);
        let margin =
            crate::counted(self.window.view_options.scrolloff).min(height / 2);
        let distance = match key {
            't' => margin,
            'z' => (height - 1) / 2,
            _ => height.saturating_sub(1),
        };
        let line =
            count.saturating_sub(1).min(self.line_count().saturating_sub(1));
        if count != 0 && self.is_paged() && self.line_at(line).is_none() {
            return self
                .error("Screen-row target is outside the resident page");
        }
        let at = if count == 0 {
            self.window.cursor
        } else {
            self.byte_at(crate::Pos {
                line,
                column: self.pos_at(self.window.cursor).column,
            })
        };
        let kind = if key == 'b' {
            Scroll::Bottom(u64::try_from(margin).unwrap_or(u64::MAX))
        } else {
            Scroll::Align
        };
        self.scroll_request(
            kind,
            at,
            -i64::try_from(distance).unwrap_or(i64::MAX),
        )
    }

    pub(crate) fn side_command(&mut self, key: char, count: usize) -> Effect {
        if self.window.view_options.wrap {
            return Effect::Nothing;
        }
        let n = i64::try_from(count.max(1)).unwrap_or(i64::MAX);
        let kind = match key {
            's' => Scroll::Start,
            'e' => Scroll::End,
            _ => Scroll::Side,
        };
        let delta = if key == 'h' { -n } else { n };
        self.scroll_request(kind, self.window.cursor, delta)
    }

    fn scroll_request(
        &mut self,
        kind: Scroll,
        at: usize,
        delta: i64,
    ) -> Effect {
        let request = RowWant {
            epoch: self.continuing(),
            at,
            delta,
            want: None,
            scroll: Some(kind),
        };
        self.row_wait =
            Some(Waiting::scroll(request.clone(), self.window.cursor));
        // The reply reads it.
        self.keep_want = true;
        self.pending.register = None;
        Effect::Rows(request)
    }
}
