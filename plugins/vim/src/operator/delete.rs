//! What a delete leaves: the text, the cursor and `.`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Effect, Vim, edited};

impl Vim {
    /// Clearing every character, or putting a single blank line over
    /// the whole text, leaves one line. Its newline already ends it.
    /// `edit` at an unterminated end would open a second line.
    pub(crate) fn leave_blank_line(&mut self) -> Effect {
        let len = self.buffer_state.text.len();
        let text = String::from("\n");
        self.buffer_state.text.clone_from(&text);
        self.joining = false;
        Effect::Edits(alloc::vec![edited(0, len, text, false)])
    }

    /// A line delete keeps the wanted column as `nostartofline` does.
    /// A character delete lands on the start of the span, even an
    /// empty one, so `di"` within `""` goes to the closing quote.
    pub(super) fn deleted(
        &mut self,
        at: usize,
        len: usize,
        linewise: bool,
    ) -> Effect {
        let all = at == 0 && len == self.buffer_state.text.len();
        let whole = !linewise && len > 0 && all;
        let effect =
            if whole { self.leave_blank_line() } else { self.remove(at, len) };
        let mut start = at.min(self.bound());
        // Past the text's end is the last line, or the fold it is in.
        if linewise && at >= self.bound() {
            start = self.drawn_line(start).0;
        }
        let line = self.line_start(start);
        self.window.cursor = if linewise {
            self.at_screen_column(line, self.window.want)
        } else {
            start
        };
        self.clamp();
        // As nvim, `.` repeats a delete that found nothing.
        if effect == Effect::Nothing {
            return Effect::Edits(Vec::new());
        }
        effect
    }
}
