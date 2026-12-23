//! Insert and Replace mode: entered, moved in, and left. A count before
//! one types its keys again on Esc, by the same way they were typed.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::Key;
use reovim_client_api::resolver::Outcome;

use crate::macros::BUDGET;
use crate::{
    CHANGE, Edit, Effect, Mode, Vim, collect, counted, edited, effect_edits,
};

/// What a count types again, and how often.
#[derive(Debug, Default)]
pub struct Repeating {
    count: usize,
    /// `o` or `O`: each time on a line of its own.
    opened: bool,
    typed: Vec<Typed>,
}

/// One thing typed.
#[derive(Clone, Debug)]
pub enum Typed {
    Key(Outcome),
    /// A paste, which goes in as it is.
    Pasted(Rc<str>),
    /// What the pair provider made of a key: `text` for the `len` bytes
    /// `ahead` of the cursor, which then goes `step` bytes on. Ahead are
    /// closing characters that were there and equal the ones it adds.
    Paired {
        ahead: usize,
        len: usize,
        text: String,
        step: usize,
    },
}

impl Vim {
    /// Insert mode at the cursor; the first edit starts a revision.
    /// Nothing is left of an insert that a selection from outside ended.
    pub(super) fn enter_insert(&mut self) -> Effect {
        self.mode = Mode::Insert;
        self.joining = false;
        self.indent = 0;
        self.window.block = None;
        self.repeating = Repeating::default();
        Effect::Moved
    }

    /// `key` entered Insert mode with `count` before it. No other key
    /// has its insert repeated: the count of `c` is the motion's.
    pub(super) fn count_insert(&mut self, key: Key, count: usize) {
        let Key::Char(c) = key else { return };
        if matches!(c, 'i' | 'I' | 'a' | 'A' | 'o' | 'O' | 'R') {
            let opened = matches!(c, 'o' | 'O');
            self.repeating = Repeating { count, opened, typed: Vec::new() };
        }
    }

    /// A count types this insert again: no move has ended that yet.
    pub(super) const fn will_repeat(&self) -> bool {
        self.repeating.count > 1
    }

    /// What a key does in these modes, kept for the count. A Backspace
    /// with nothing before it is not typed again either, and a key the
    /// pair provider is asked about is kept once it is answered.
    pub(super) fn inserted(&mut self, outcome: Outcome) -> Effect {
        let kept = matches!(
            outcome,
            Outcome::Insert(_) | Outcome::Newline | Outcome::Backspace
        )
        .then(|| Typed::Key(outcome.clone()));
        let effect = self.inserted_once(outcome);
        if let Some(kept) = kept
            && !matches!(effect, Effect::Nothing | Effect::Pair(_))
        {
            self.keep(kept);
        }
        effect
    }

    pub(super) fn keep(&mut self, typed: Typed) {
        if self.repeating.count > 1 {
            self.repeating.typed.push(typed);
        }
    }

    /// Keeps the pair provider's answer by where it is from the cursor.
    pub(super) fn keep_answer(
        &mut self,
        at: usize,
        len: usize,
        text: &str,
        cursor: usize,
    ) {
        let here = self.window.cursor;
        let from = (at.checked_sub(here), cursor.checked_sub(here));
        if let (Some(ahead), Some(step)) = from {
            let text = String::from(text);
            self.keep(Typed::Paired { ahead, len, text, step });
        }
    }

    fn type_again(&mut self, typed: Typed) -> Effect {
        let (ahead, len, text, step) = match typed {
            Typed::Key(outcome) => return self.inserted_once(outcome),
            Typed::Pasted(text) => return self.pasted_in(&text),
            Typed::Paired { ahead, len, text, step } => {
                (ahead, len, text, step)
            }
        };
        let cursor = self.window.cursor;
        let at = cursor + ahead;
        if self.buffer_state.text.get(at..at + len).is_none() {
            return Effect::Nothing;
        }
        let effect = self.edit(at, len, text);
        self.window.cursor = self.inside(cursor + step);
        effect
    }

    /// A move inside an insert ends its undo step and its count, as in
    /// Vim, and off its line drops an indent nothing was typed after.
    /// One with nowhere to go does neither.
    pub(super) fn arrow(
        &mut self,
        motion: impl FnOnce(&mut Self) -> Effect,
    ) -> Effect {
        let from = self.window.cursor;
        let effect = motion(self);
        if effect == Effect::Nothing {
            return effect;
        }
        let dropped = self.indent_left(from);
        self.parted();
        self.indent = 0;
        self.repeating = Repeating::default();
        self.replacing.clear();
        if let Some(block) = &mut self.window.block {
            block.left();
        }
        dropped.unwrap_or(effect)
    }

    /// Esc: what was typed typed again, as often as the count has left,
    /// then back to Normal mode.
    pub(super) fn leave_typing(&mut self) -> Effect {
        let Repeating { count, opened, typed } =
            core::mem::take(&mut self.repeating);
        let what =
            if self.mode == Mode::Replace { "Replace" } else { "Insert" };
        let keys = typed.len() + usize::from(opened);
        let pasted = typed.iter().map(|typed| match typed {
            Typed::Pasted(text) => text.len(),
            _ => 0,
        });
        // More than one change takes would only be made and taken back.
        let refused = keys.saturating_mul(count) > BUDGET
            || pasted.sum::<usize>().saturating_mul(count) > CHANGE;
        let again = if refused || keys == 0 { 0 } else { count.max(1) - 1 };
        // What the provider answered is kept: it is not asked again.
        let pairing = core::mem::take(&mut self.pairing);
        let line = opened.then_some(Typed::Key(Outcome::Newline));
        let once = || line.iter().chain(&typed).cloned();
        let mut edits = Vec::new();
        for typed in core::iter::repeat_n((), again).flat_map(|()| once()) {
            let effect = self.type_again(typed);
            collect(&mut edits, effect);
        }
        self.pairing = pairing;
        let mut edits = self.as_one(&edits);
        self.replacing.clear();
        let ended = self.leave_insert();
        put_below(&mut edits, effect_edits(&ended));
        if refused {
            let what = alloc::format!("E: {what} count exceeds replay budget");
            self.error(&what);
        }
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    /// `edits`, already made one after the other, as the one edit they
    /// come to: the marks and folds of a long file move once.
    fn as_one(&self, edits: &[Edit]) -> Vec<Edit> {
        let Some(first) = edits.first() else { return Vec::new() };
        // Where it is, and the bytes there before and after.
        let (mut at, mut old, mut new) = (counted(first.at), 0, 0);
        for edit in edits {
            let from = counted(edit.at);
            let to = from + counted(edit.len);
            let more = at.saturating_sub(from) + to.saturating_sub(at + new);
            at = at.min(from);
            old += more;
            new = new + more - (to - from) + edit.text.len();
        }
        let text = String::from(&self.buffer_state.text[at..at + new]);
        alloc::vec![edited(at, old, text, first.join)]
    }
}

/// Adds `more`, made after `edits`. A block's other rows are all below
/// the one typed on, and go before it: from the bottom up they are one
/// batch, and move the marks and folds once.
fn put_below(edits: &mut Vec<Edit>, more: &[Edit]) {
    let past = |edit: &Edit| edit.at + edit.text.len() as u64;
    if let [typed] = edits.as_slice()
        && more.iter().all(|edit| edit.at >= past(typed))
    {
        let (typed, end) = (typed.clone(), past(typed));
        let before = typed.at + typed.len;
        *edits = more.to_vec();
        for edit in &mut *edits {
            edit.at = edit.at - end + before;
        }
        edits.push(typed);
    } else {
        edits.extend_from_slice(more);
    }
}
