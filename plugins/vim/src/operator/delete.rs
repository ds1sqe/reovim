//! What a delete leaves: the text, the cursor and `.`.

use alloc::string::String;

use crate::{Effect, Mode, Vim, edited};

impl Vim {
    /// Clearing every character, or putting a single blank line over
    /// the whole text, leaves one line. Its newline already ends it.
    /// `edit` at an unterminated end would open a second line.
    pub(crate) fn leave_blank_line(&mut self) -> Effect {
        let len = self.buffer_state.text.len();
        let text = String::from("\n");
        self.swap(0, len, &text);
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
        let effect = if effect == Effect::Nothing && all {
            // As in Neovim, a delete in a text of no lines is no step.
            Effect::Edits(alloc::vec![])
        } else if effect == Effect::Nothing {
            self.nothing_changed()
        } else {
            effect
        };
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
        effect
    }

    /// After a charwise change: insert mode where the span was, its
    /// typing joining the delete's revision.
    pub(super) fn changed(&mut self, at: usize, len: usize) -> Effect {
        let mut effect = self.remove(at, len);
        if effect == Effect::Nothing {
            self.joining = false;
            effect = self.nothing_changed();
        }
        self.window.cursor = at;
        self.mode = Mode::Insert;
        self.indent = None;
        effect
    }
}
