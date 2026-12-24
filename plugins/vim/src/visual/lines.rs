//! `V` and `@` with a register: its keys on each of the selected lines.

use alloc::vec;

use crate::{Effect, Fed, Mode, Vim};

/// The code of no key: it stands in the host's queue behind the keys of
/// one line, so that none of them reaches into the next line's.
///
/// ```
/// use reovim_plugin_vim::{BETWEEN_LINES, Key};
/// assert_eq!(Key::of(BETWEEN_LINES), None);
/// ```
pub const BETWEEN_LINES: u64 = u64::MAX;

/// A macro on lines counted from 0, those from `next` on still to come.
#[derive(Debug)]
pub struct Run {
    name: char,
    next: usize,
    last: usize,
}

impl Vim {
    /// As nvim, the lines are the numbers they had, whatever the macro
    /// adds or takes, and a count is not used.
    pub(super) fn macro_on_lines(&mut self, name: char) -> Effect {
        let (lo, hi) = self.ends();
        let (next, last) = (self.pos_at(lo).line, self.pos_at(hi).line);
        // As with any macro, a run begun by another is undone with it.
        if !self.macros.fed {
            let origin = self.byte_at(self.window.visual_origin);
            let want = self.cells(self.line_start(origin), origin);
            self.macros.began = Some((self.position_of(origin), want));
        }
        self.leave_visual();
        self.repeat.record.clear();
        self.macros.runs.push(Run { name, next, last });
        Effect::Fed(Fed { keys: vec![BETWEEN_LINES], repeat: false })
    }

    /// The keys for the next line of the run begun last, with the cursor
    /// on it, or `None` after its last line. A selection that the line
    /// before left open goes on, as in nvim.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{BETWEEN_LINES, Effect, Fed, Key, Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\ncd\n");
    /// vim.recorded_keys('a', &[Key::Char('x').code()]);
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// let mut last = Effect::Nothing;
    /// for c in "Vj@a".chars() {
    ///     last = vim.key(keyed(Key::Char(c), origin::TYPED, &none));
    /// }
    /// let fed = |key| Effect::Fed(Fed { keys: vec![key], repeat: false });
    /// assert_eq!(last, fed(BETWEEN_LINES));
    /// assert_eq!(vim.next_line(), Some(fed(u64::from('x'))));
    /// assert_eq!(vim.position(), (0, 0));
    /// assert_eq!(vim.next_line(), Some(fed(u64::from('x'))));
    /// assert_eq!(vim.position(), (1, 0));
    /// assert_eq!(vim.next_line(), None);
    /// ```
    pub fn next_line(&mut self) -> Option<Effect> {
        let run = self.macros.runs.last_mut()?;
        if run.next > run.last {
            self.macros.runs.pop();
            self.say_failed();
            return None;
        }
        run.next += 1;
        let (line, name) = (run.next, run.name);
        self.window.cursor = self.at_line(line);
        self.window.want = 0;
        self.row_want = None;
        let record = core::mem::take(&mut self.repeat.record);
        let began = self.macros.began;
        let effect = self.macro_run(name, 1);
        self.macros.began = began;
        self.repeat.record = record;
        // It is no key of its own: the first of the line sets the column.
        self.keep_want = false;
        Some(effect)
    }

    /// The keys of a later line took the error of one before out of the
    /// row. It is no new notice: it was one when it was made.
    fn say_failed(&mut self) {
        if self.macros.runs.is_empty()
            && let Some(message) = self.macros.failed.take()
        {
            self.message = message;
        }
    }

    /// Whether keys so far leave a command, a line or an insert open. A
    /// selection is not one: the next command goes on with it.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Key, Vim, keyed};
    /// let mut vim = Vim::default();
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('d'), origin::TYPED, &none));
    /// assert!(vim.line_open());
    /// vim.key(keyed(Key::Esc, origin::TYPED, &none));
    /// assert!(!vim.line_open());
    /// ```
    #[must_use]
    pub const fn line_open(&self) -> bool {
        !matches!(self.mode, Mode::Normal | Mode::Visual(_))
            || !self.held.keys.is_empty()
            || self.pending.is_open()
            || self.pending.register.is_some()
    }
}
