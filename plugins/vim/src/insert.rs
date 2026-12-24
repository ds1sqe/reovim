//! Insert and Replace mode: entered, moved in, and left. A count before
//! one types its keys again on Esc, by the same way they were typed.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::Key;
use reovim_client_api::resolver::Outcome;

use crate::limit::{Stood, too_large};
use crate::macros::BUDGET;
use crate::{
    CHANGE, Edit, Effect, Mode, Vim, collect, counted, edited, effect_edits,
    minimal_edit,
};

/// What a count types again, and how often.
#[derive(Debug, Default)]
pub struct Repeating {
    count: usize,
    /// `o` or `O`: each time on a line of its own.
    opened: bool,
    typed: Vec<Typed>,
    /// The bytes put in so far, which one undo takes back with the rest.
    pub put: usize,
}

/// One thing typed.
#[derive(Clone, Debug)]
pub enum Typed {
    Key(Outcome),
    /// A paste, which goes in as it is.
    Pasted(Rc<str>),
    /// Ctrl-W and its like, `0` for Ctrl-D after a `0`.
    Control(char),
    Text(String),
    Delete,
    /// Put before the cursor, or above its line when `whole`.
    Put {
        whole: bool,
        text: String,
    },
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

/// What typing the keys once more did, by where it was from the cursor.
/// Two times alike read the same text before the cursor and left it to the
/// next one, so all that follow are alike too.
#[derive(Debug, PartialEq, Eq)]
struct Once {
    /// How far before the cursor it began, and what then stood there.
    back: usize,
    put: String,
    /// The part of that which is new, and how far before the cursor.
    before: usize,
    text: String,
    /// How far into the new text the cursor went, and the indent pending.
    step: usize,
    indent: Option<usize>,
}

impl Vim {
    /// Insert mode at the cursor; the first edit starts a revision.
    /// Nothing is left of an insert that a selection from outside ended.
    pub(super) fn enter_insert(&mut self) -> Effect {
        self.mode = Mode::Insert;
        self.joining = false;
        self.indent = None;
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
            let put = self.trial.put();
            self.repeating =
                Repeating { count, opened, typed: Vec::new(), put };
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
            Typed::Control(c) => return self.controlled(c),
            Typed::Delete => return self.take_ahead(),
            Typed::Text(text) => return self.put_text_in(&text),
            Typed::Put { whole, text } => {
                return self.put_whole(whole, &text);
            }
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
        self.indent = None;
        self.repeating = Repeating::default();
        self.replacing.clear();
        self.typing_went();
        if let Some(block) = &mut self.window.block {
            block.left();
        }
        dropped.unwrap_or(effect)
    }

    /// Esc: what was typed typed again, as often as the count has left,
    /// then back to Normal mode.
    pub(super) fn leave_typing(&mut self) -> Effect {
        let Repeating { count, opened, typed, put } =
            core::mem::take(&mut self.repeating);
        let keys = typed.len() + usize::from(opened);
        let times = if keys == 0 { 0 } else { count.max(1) - 1 };
        self.counted_by(count);
        self.trial.held = if times > 0 { put } else { 0 };
        // What the provider answered is kept: it is not asked again.
        let pairing = core::mem::take(&mut self.pairing);
        let line = opened.then_some(Typed::Key(Outcome::Newline));
        let line: Vec<_> = line.into_iter().chain(typed).collect();
        let stood = self.stood();
        let again = self.type_times(&line, times);
        if again.is_err() {
            self.back_to(stood);
        }
        self.pairing = pairing;
        let refused = again.as_ref().err().cloned();
        let mut edits = self.as_one(&again.unwrap_or_default());
        self.replacing.clear();
        self.typing_ended();
        let ended = self.leave_insert();
        put_below(&mut edits, effect_edits(&ended));
        if let Some(why) = refused {
            self.error(&why);
        }
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    /// `line` typed `times` more, or why not. The keys are typed one by one
    /// until two times are alike; the rest of them are then one text.
    fn type_times(
        &mut self,
        line: &[Typed],
        times: usize,
    ) -> Result<Vec<Edit>, String> {
        let (mut edits, mut last) = (Vec::new(), None);
        let mut put = self.trial.held;
        let (mut done, mut alike) = (0, false);
        while done < times && !alike {
            done += 1;
            within(line.len().saturating_mul(done), 0)?;
            let stood = self.stood();
            let made = self.type_line(line);
            put += made.iter().map(|edit| edit.text.len()).sum::<usize>();
            within(0, put)?;
            let again = self.once_more(&made, stood);
            edits.extend(made);
            alike = again.is_some() && again == last;
            last = again;
        }
        if let Some(again) = last.filter(|_| alike) {
            let left = times - done;
            let rest = again.text.len().saturating_mul(left);
            within(0, put.saturating_add(rest))?;
            edits.push(self.all_again(&again, left));
        }
        Ok(edits)
    }

    fn type_line(&mut self, line: &[Typed]) -> Vec<Edit> {
        let mut edits = Vec::new();
        for typed in line {
            let effect = self.type_again(typed.clone());
            collect(&mut edits, effect);
        }
        edits
    }

    /// What `edits` did since the text `stood`; `None` where they took
    /// something or read what is after the cursor, and so may differ from
    /// the next.
    fn once_more(&self, edits: &[Edit], stood: Stood) -> Option<Once> {
        let nothing = || edited(stood.cursor, 0, String::new(), true);
        let whole = self.as_one(edits).pop().unwrap_or_else(nothing);
        let at = counted(whole.at);
        let old = self.before(stood, at, &whole.text);
        let back = stood.cursor.checked_sub(at)?;
        let new = minimal_edit(at, &old, &whole.text, true);
        let step = self.window.cursor.checked_sub(stood.cursor)?;
        let grows = new.len == 0 && new.text.is_char_boundary(step);
        (grows && old.len() <= back).then(|| Once {
            back,
            put: whole.text,
            before: stood.cursor - counted(new.at),
            text: new.text,
            step,
            indent: self.indent,
        })
    }

    /// `again`, `times` over, as one edit.
    fn all_again(&mut self, again: &Once, times: usize) -> Edit {
        let at = self.window.cursor - again.before;
        let (left, right) = again.text.split_at(again.step);
        let text =
            alloc::format!("{}{}", left.repeat(times), right.repeat(times));
        self.swap(at, 0, &text);
        self.window.cursor += left.len() * times;
        edited(at, 0, text, true)
    }

    /// `edits`, already made one after the other, as the one edit they
    /// come to: the marks and folds of a long file move once.
    pub(crate) fn as_one(&self, edits: &[Edit]) -> Vec<Edit> {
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

/// Whether a count may type so many keys one by one, and put in `size`
/// bytes with them.
fn within(keys: usize, size: usize) -> Result<(), String> {
    if keys > BUDGET {
        let why = "E: count too large: the keys are over";
        return Err(alloc::format!("{why} {BUDGET}"));
    }
    if size > CHANGE { Err(too_large(true)) } else { Ok(()) }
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
