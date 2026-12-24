//! The keys of a macro or a `.` in the queue: put at its front, dropped
//! by a bell, and kept apart where a macro runs on each of some lines.

use alloc::format;
use alloc::vec::Vec;

use reovim_client_api::{Key, keyboard, origin};
use reovim_plugin_vim::BETWEEN_LINES;

use super::{BUDGET, Calls, Editor, Error, Input, TYPED};

/// One key a macro or a `.` feeds, as the record spells it: a code,
/// carrying the press of the key that asked for it. The engine reads
/// a `Key` of it at its own entry, and the host reads none.
const fn fed(key: u64, origin: u64, from: &keyboard::Press) -> Input {
    let press = keyboard::Press { key, when: from.when, source: from.source };
    Input { press, origin, released: false }
}

/// Whether `input` stands behind the keys of one line of such a run.
pub const fn ends_line(input: &Input) -> bool {
    input.press.key == BETWEEN_LINES && input.origin != TYPED
}

impl Editor {
    /// The tail every key and every crank has: what was let go back at
    /// the queue's front, then the bell or the budget dropping what a
    /// macro fed.
    pub(super) fn tail(&self) {
        // The hand-off first: each released input carries the origin
        // it was taken with, so the sweep below reads the queue alone
        // and the engine keeps no copy to sweep beside it.
        let released = self.vim.borrow_mut().released();
        let mut queue = self.queue.borrow_mut();
        for input in released.into_iter().rev() {
            queue.push_front(input);
        }
        drop(queue);
        let exhausted = self.spent.get() >= BUDGET;
        if self.vim.borrow_mut().rung() || exhausted {
            self.drop_fed(!exhausted);
            self.vim.borrow_mut().cancel();
        }
        if exhausted {
            self.says(&format!("@: stopped after {BUDGET} keys"));
        }
    }

    /// Drop the keys nobody typed: all of them, or with `one_line` those
    /// of the line in hand, where a macro runs on several.
    pub(super) fn drop_fed(&self, one_line: bool) {
        let mut queue = self.queue.borrow_mut();
        let mut kept = false;
        queue.retain(|input| {
            kept |= one_line && ends_line(input);
            kept || input.origin == TYPED
        });
    }

    /// `mark` has come: the keys for one line are done. What they left
    /// open ends as by Esc, and the next line's go in front of `mark`.
    pub(super) fn line_ended(
        &self,
        ctx: &dyn Calls,
        mark: Input,
    ) -> Result<bool, Error> {
        if self.vim.borrow().line_open() {
            let esc = fed(Key::Esc.code(), origin::FED, &mark.press);
            let mut queue = self.queue.borrow_mut();
            queue.push_front(mark);
            queue.push_front(esc);
            return Ok(true);
        }
        let next = self.vim.borrow_mut().next_line();
        let Some(keys) = next else { return Ok(true) };
        // Each line has the whole budget, but not in a run of a run,
        // which may be without end.
        if !self.running_keys() {
            self.spent.set(0);
        }
        self.queue.borrow_mut().push_front(mark);
        self.performed(ctx, keys).map(|()| true)
    }

    /// Keep only the fed prefix the remaining budget can reach, plus a
    /// sentinel. Typed input is never cancelled by a replay's bound.
    ///
    /// `repeat` is whether these are the keys `.` answered, which run
    /// as a repeat's: the queue carries that as far as `Vim::fed`, so
    /// a `.` inside `@a` ends where its own keys end.
    pub(super) fn replayed(&self, mut keys: Vec<u64>, repeat: bool) {
        let capacity = (BUDGET + 1).saturating_sub(self.spent.get());
        keys.truncate(capacity);
        let mut spare = capacity - keys.len();
        // The press of the key that made them, which the engine holds
        // as the input it is running: the `@a` or the `.`, so the
        // host invents no keyboard for what it feeds.
        let Some(maker) = self.vim.borrow().taken().cloned() else { return };
        let origin = if repeat { origin::REPEAT } else { origin::FED };
        let mut queue = self.queue.borrow_mut();
        queue.retain(|input| {
            // A released key charges nothing, so the bound it was
            // charged under is already spent on the key it came from;
            // every other key nobody typed is one this bound holds,
            // as [`Self::key`] charges it.
            let fed =
                !input.released && input.origin != TYPED && !ends_line(input);
            let keep = !fed || spare != 0;
            spare = spare.saturating_sub(usize::from(fed));
            keep
        });
        for key in keys.into_iter().rev() {
            queue.push_front(fed(key, origin, &maker.press));
        }
    }
}
