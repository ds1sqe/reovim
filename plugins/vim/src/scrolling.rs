//! Window-top commands retain a continuation until layout can answer.

use crate::{Effect, RowWant, Scroll, Vim, rows::Waiting};

impl Vim {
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
        Effect::Rows(request)
    }
}
