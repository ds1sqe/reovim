//! Window-top commands retain a continuation until layout can answer.

use crate::{Effect, Key, RowWant, Scroll, Vim, rows::Waiting};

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
    /// Scroll only far enough to keep the cursor in the visible rows.
    pub(crate) fn scrolled(&mut self, height: usize) {
        self.reveal(self.position().0, height.max(1));
    }

    /// As nvim, a key starts from a window that shows the cursor, and
    /// no frame need have been painted since the last.
    pub(crate) const fn start_shown(&mut self, line: usize) {
        if self.window.rows > 0 && self.preview.is_none() {
            self.reveal(line, self.window.rows);
        }
    }

    const fn reveal(&mut self, line: usize, height: usize) {
        if line < self.window.top {
            self.window.top = line;
        } else if line >= self.window.top.saturating_add(height) {
            self.window.top = line + 1 - height;
        }
    }

    /// As nvim, a scroll leaves the wanted column, and the cursor goes
    /// there on another line, unless that part of it is above the top.
    pub(crate) fn kept_column(&mut self, from: usize, want: usize) {
        self.window.want = want;
        let start = self.line_start(self.window.cursor);
        let to = self.at_screen_column(start, want) + self.origin();
        if start != self.line_start(from)
            && self.window.row_top.is_none_or(|top| to >= top)
        {
            self.wanted_in(start, want);
        }
    }

    /// A click or the wheel in the active window.
    pub(crate) fn pointer_moved(
        &mut self,
        at: PointerPlace,
        click: bool,
    ) -> Effect {
        let (from, want) = (self.window.cursor, self.window.want);
        let effect = self.arrow(|vim| vim.wheeled(at.cursor));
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
        first: char,
        key: Key,
        count: usize,
    ) -> Option<Effect> {
        let ('z', Key::Char(c)) = (first, key) else { return None };
        let effect = match c {
            'c' | 'o' | 'a' | 'R' | 'M' | 'j' | 'k' | 'v' => {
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
