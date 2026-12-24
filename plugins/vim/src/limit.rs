//! The most text one change puts in. A larger one would reach the history
//! as several states, one of them without a part of the text, so it is
//! taken back whole before a mark, a register, `.`, undo or the host sees
//! any of it.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;

use crate::operator::Took;
use crate::visual::BlockInsert;
use crate::{
    Edit, Effect, Key, Mode, Pos, Register, Vim, VisualPut, effect_edits,
    minimal_edit,
};

/// The most text one edit of a call declares, and the most edits.
pub const PART: usize = 1 << 20;
const EDITS: usize = 256;

/// The most text a draft keeps pending, and so the most a change puts in.
///
/// What a change passes over between its edits counts too, but for the
/// widest such stretches. That is counted by edits, and `:s` makes one a
/// line: far changes on many lines fit where the same ones on a single
/// line do not.
///
/// ```
/// use reovim_plugin_vim::{CHANGE, Vim};
/// let mut vim = Vim::default();
/// vim.loaded(b"a\n");
/// vim.ran(|vim| vim.replace(0, 1, "b".repeat(CHANGE + 1)));
/// assert_eq!(vim.saying(), "E: the change is over 15 MiB");
/// assert_eq!(vim.text(), "a\n");
/// ```
pub const CHANGE: usize = 15 * PART;

/// How many runs a batch goes as: once each is cut into parts, `CHANGE`
/// bytes of them are still at most `EDITS`.
const RUNS: usize = EDITS - 2 * CHANGE / PART;

type Taken = (Option<char>, Register, Took);

/// What an effect did to the text, the registers and `.`, kept until
/// the change is known to fit.
#[derive(Debug, Default)]
pub struct Trial {
    /// Where, how much now stands there, and what stood there.
    swapped: Vec<(usize, usize, String)>,
    /// Whether the letters typed before it are of an undo step still open.
    pub joining: bool,
    taken: Vec<Taken>,
    last: Option<Vec<Key>>,
    /// The block insert that ends with this change.
    pub block: Option<BlockInsert>,
    /// A count asked for the text it puts in.
    counted: bool,
    /// The bytes a counted insert put in before this change, which is of
    /// the same undo step.
    pub held: usize,
    /// It would be over `CHANGE`, and was not made.
    over: bool,
}

/// Where a change under way stood, for what follows to be taken back.
#[derive(Clone, Copy, Debug)]
pub struct Stood {
    swapped: usize,
    pub cursor: usize,
    indent: Option<usize>,
    joining: bool,
}

/// What stood before a block insert, given back when its last part, the
/// rows below the typed one, is refused.
#[derive(Clone, Debug)]
pub struct Before {
    cursor: Pos,
    /// The registers, where the insert is a `c` and so writes them.
    registers: Option<(Option<Register>, BTreeMap<char, Register>)>,
    text: String,
    /// Whether undo takes back the insert and nothing else: not in a
    /// macro that made changes before it.
    own: bool,
    /// The undo steps an arrow key ended inside the insert.
    pub steps: usize,
}

impl Trial {
    pub fn takes(&mut self, name: Option<char>, taken: Register, took: Took) {
        self.taken.push((name, taken, took));
    }

    /// The bytes the change under way put in.
    pub fn put(&self) -> usize {
        self.swapped.iter().map(|(_, len, _)| len).sum()
    }
}

/// Before which of `edits`, one batch from the bottom up, a call leaves
/// out the text that lies between two of them, so that it takes them all;
/// `None` when no call does.
///
/// ```
/// use reovim_plugin_vim::{CHANGE, cuts, edited};
/// let edit = |at| edited(at, 0, "x".into(), true);
/// assert_eq!(cuts(&[edit(8), edit(0)]), Some(vec![]));
/// let far = [edit(CHANGE), edit(0)];
/// assert_eq!(cuts(&far), Some(vec![1]));
/// ```
#[must_use]
pub fn cuts(edits: &[Edit]) -> Option<Vec<usize>> {
    let gap = |&at: &usize| {
        crate::counted(edits[at - 1].at - edits[at].at - edits[at].len)
    };
    let mut cuts: Vec<usize> = (1..edits.len()).collect();
    let put: usize = edits.iter().map(|edit| edit.text.len()).sum();
    let size = put + cuts.iter().map(gap).sum::<usize>();
    if size <= CHANGE {
        return Some(Vec::new());
    }
    cuts.sort_by_key(|at| Reverse(gap(at)));
    cuts.truncate(RUNS - 1);
    let size = size - cuts.iter().map(gap).sum::<usize>();
    cuts.sort_unstable();
    (size <= CHANGE).then_some(cuts)
}

/// Why a change over the limit is refused, `counted` or not.
pub fn too_large(counted: bool) -> String {
    let count = if counted { "count too large: " } else { "" };
    alloc::format!("E: {count}the change is over {} MiB", CHANGE >> 20)
}

impl Vim {
    /// `text` in place of the `len` bytes at `at`: the one door a change
    /// reaches the text through, so that it can be taken back.
    pub(crate) fn swap(&mut self, at: usize, len: usize, text: &str) {
        if self.trial.swapped.is_empty() {
            self.trial.joining = self.joining;
        }
        let old = String::from(&self.buffer_state.text[at..at + len]);
        self.trial.swapped.push((at, text.len(), old));
        self.repeating.put += text.len();
        self.put_there(at, len, text);
    }

    /// The one place that writes the text a key changes, and changes back.
    fn put_there(&mut self, at: usize, len: usize, text: &str) {
        self.buffer_state.text.replace_range(at..at + len, text);
        self.replacing.changed(at);
    }

    /// Whether a change may put in `size` bytes, `n` being the count
    /// before it: asked before they are made, for a count can ask for more
    /// than there is memory. One that may not is refused as a whole, and
    /// the command returns with nothing more done.
    pub(crate) const fn room(&mut self, size: usize, n: usize) -> bool {
        self.counted_by(n);
        self.trial.over |= size > CHANGE;
        size <= CHANGE
    }

    /// The count of the change under way, for what a refusal of it says.
    pub(crate) const fn counted_by(&mut self, n: usize) {
        self.trial.counted |= n > 1;
    }

    pub(crate) const fn stood(&self) -> Stood {
        Stood {
            swapped: self.trial.swapped.len(),
            cursor: self.window.cursor,
            indent: self.indent,
            joining: self.joining,
        }
    }

    /// The text as it `stood`, and the cursor in it.
    pub(crate) fn back_to(&mut self, stood: Stood) {
        for (at, len, old) in
            self.trial.swapped.split_off(stood.swapped).into_iter().rev()
        {
            self.put_there(at, len, &old);
        }
        self.window.cursor = stood.cursor;
        self.indent = stood.indent;
        self.joining = stood.joining;
    }

    /// What was at `at` before all that was put in since it `stood`, `now`
    /// being what is there and holding all of that.
    pub(crate) fn before(&self, stood: Stood, at: usize, now: &str) -> String {
        let mut text = String::from(now);
        for (from, len, old) in self.trial.swapped[stood.swapped..].iter().rev()
        {
            text.replace_range(from - at..from - at + len, old);
        }
        text
    }

    /// The change under way is what `.` repeats, unless it is refused.
    pub(crate) fn repeats(&mut self) {
        let record = core::mem::take(&mut self.repeat.record);
        if self.uneditable().is_some() {
            return;
        }
        let last = core::mem::replace(&mut self.repeat.last, record);
        self.trial.last.get_or_insert(last);
    }

    /// Whether the draft takes `edits` as one change, with the `held`
    /// bytes put in before them.
    fn fits(&self, edits: &[Edit], held: usize) -> bool {
        let put: usize = edits.iter().map(|edit| edit.text.len()).sum();
        put.saturating_add(held) <= CHANGE
            && (!self.is_batch(edits) || cuts(edits).is_some())
    }

    /// What a block insert that begins now changes; `takes` when it is a
    /// `c`.
    pub(crate) fn before_block(&self, takes: bool) -> Before {
        let registers = || (self.register.clone(), self.registers.clone());
        let shared =
            (self.macros.fed || self.global.busy) && self.macros.joined;
        Before {
            cursor: self.pos_at(self.window.cursor),
            registers: takes.then(registers),
            text: self.buffer_state.text.clone(),
            own: !shared,
            steps: 0,
        }
    }

    /// The row typed on, and what a `c` took, as before the block insert:
    /// one undo of each of its steps, `joining` telling whether the last
    /// has a change, or where that is not the insert alone, one more change.
    /// Where a `c` took too much to be put back by one, it is the undo all
    /// the same, and the registers keep what was taken.
    fn uninserted(&mut self, before: Before, joining: bool) -> Effect {
        let back = self.rows_back(&before.text);
        let fits = !before.own && self.fits(&back, 0);
        if (before.own || fits)
            && let Some((unnamed, named)) = before.registers
        {
            (self.register, self.registers) = (unnamed, named);
        }
        let origin = before.cursor;
        if fits {
            *self.buffer_state.text = before.text;
            self.window.cursor = self.byte_at(origin);
            self.clamp();
            return Effect::Edits(back);
        }
        let steps = before.steps + usize::from(joining);
        let made = self.buffer_state.undone.before.iter_mut().rev();
        for (step, change) in made.take(steps).enumerate() {
            change.put = Some(VisualPut {
                origin,
                lines: (origin.line, origin.line),
                back: None,
                goes_on: step + 1 < steps,
                ends: (origin, origin),
            });
        }
        self.buffer_state.undone.walking = Some(false);
        self.macros.joined = false;
        Effect::Undo
    }

    /// The text back to `old`, of as many lines, as one batch.
    fn rows_back(&self, old: &str) -> Vec<Edit> {
        let now = self.buffer_state.text.split('\n');
        let mut at = 0;
        let mut edits: Vec<Edit> = now
            .zip(old.split('\n'))
            .filter_map(|(now, old)| {
                let start = at;
                at += now.len() + 1;
                (now != old).then(|| minimal_edit(start, now, old, true))
            })
            .collect();
        edits.reverse();
        edits
    }

    /// What an operator took, in its registers. The unnamed one is then
    /// the named one whole, as Vim's points at the register last written.
    fn filed(&mut self, (name, taken, took): Taken) {
        let named = self.store_named(name, &taken);
        let whole = named.and_then(|name| self.registers.get(&name).cloned());
        self.store_history(&taken, took, name.is_some());
        self.register = Some(whole.unwrap_or(taken));
    }

    /// Take back what `effect` did when it is too large for one change, or
    /// the text takes none; `before` and `typed` are
    /// [`Vim::changing`]'s. One that stands gives the registers what it
    /// took. True when nothing of `effect` is left to move marks by.
    pub(crate) fn takes_back(
        &mut self,
        (line, column): (usize, usize),
        effect: &mut Effect,
        typed: bool,
    ) -> bool {
        let trial = core::mem::take(&mut self.trial);
        let edits = effect_edits(effect);
        let begins =
            !typed && matches!(self.mode, Mode::Insert | Mode::Replace);
        // As nvim, an edit is refused before it finds nothing to change.
        let asked =
            self.fixed && (begins || matches!(effect, Effect::Edits(_)));
        let tried = trial.over || !edits.is_empty() || asked;
        let why = if tried && let Some(why) = self.uneditable() {
            Cow::Borrowed(why)
        } else if !trial.over && self.fits(edits, trial.held) {
            trial.taken.into_iter().for_each(|taken| self.filed(taken));
            return false;
        } else {
            too_large(trial.counted).into()
        };
        for (at, len, old) in trial.swapped.into_iter().rev() {
            self.put_there(at, len, &old);
        }
        if let Some(last) = trial.last {
            self.repeat.last = last;
        }
        self.buffer_state.undone.saved = None;
        self.buffer_state.undone.put = None;
        self.buffer_state.undone.idle = None;
        self.buffer_state.marks.in_place = false;
        self.buffer_state.marks.around = None;
        self.buffer_state.marks.broken = None;
        self.window.cursor =
            self.at_column(self.line_at(line).unwrap_or(0), column);
        self.window.block = None;
        self.indent = None;
        self.joining = typed && trial.joining;
        if !typed {
            self.mode = Mode::Normal;
            self.clamp();
        }
        *effect = self.error(&why);
        if let Some(block) = trial.block {
            *effect = self.uninserted(block.before, trial.joining);
            return *effect == Effect::Undo;
        }
        true
    }
}
